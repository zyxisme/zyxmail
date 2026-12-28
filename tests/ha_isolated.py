"""Disposable, loopback-only integration tests. Never uses the operator's configuration."""
from contextlib import closing
import datetime as dt
import email.message
import http.client
import http.server
import imaplib
import ipaddress
import json
import os
from pathlib import Path
import poplib
import pwd
import re
import secrets
import shutil
import signal
import smtplib
import socket
import ssl
import subprocess as sp
import sys
import tempfile
import threading
import time
import urllib.parse
import xml.etree.ElementTree as xml

ROOT = Path(__file__).resolve().parents[1]
WORK = ROOT / "target"
SANDBOX = Path("/mnt")
STAGE = "preflight"
LOOP = str(ipaddress.IPv4Address(127 << 24 | 1))


def stage(label):
    global STAGE
    STAGE = label
    print("check:", STAGE, flush=True)


def require(condition):
    if not condition:
        raise RuntimeError()


def run(*args, **kw):
    return sp.run(args, check=True, capture_output=True, **kw).stdout


def binary(*args):
    rows = run("cargo", *args, "--offline", "--locked", "--message-format=json")
    files = [j["executable"] for j in map(json.loads, rows.splitlines())
             if j.get("executable") and j["target"]["kind"] == ["bin"]]
    require(len(files) == 1)
    return files[0]


def isolated():
    require(os.geteuid() == 0 and not sys.flags.optimize)
    require(os.stat(WORK).st_dev != os.stat("/").st_dev)
    require(Path(os.environ.get("CARGO_TARGET_DIR", WORK)).resolve().stat().st_dev == WORK.stat().st_dev)
    require(Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).stat().st_dev == WORK.stat().st_dev)
    os.environ["TMPDIR"] = str(WORK)
    stage("compile")
    binaries = [binary("test", "--no-run"), binary("build")]
    stage("private network and mount")
    with tempfile.TemporaryDirectory(dir=WORK) as directory:
        temp = Path(directory)
        env = dict(os.environ, HA_WORK=str(temp))
        for path, name in zip(binaries, ("unit", "server")):
            shutil.copyfile(path, temp / name)
            (temp / name).chmod(0o755)
        for path in (ROOT / "schema/postgres").glob("*.sql"):
            shutil.copyfile(path, temp / path.name)
            (temp / path.name).chmod(0o644)
        cfg = re.search(r'fn load\(\).*?match env::var\("([A-Z0-9_]+)"', (ROOT / "src/main.rs").read_text(), re.S)
        env["HA_CONFIG_VAR"] = cfg.group(1)
        result = sp.run(["unshare", "--net", "--mount", "--pid", "--fork", "--kill-child",
                         sys.executable, __file__, "--child"], env=env, stderr=sp.DEVNULL)
        return result.returncode


def sandbox():
    require(os.geteuid() == 0 and os.getpid() == 1)
    run("mount", "--make-rprivate", "/")
    run("ip", "link", "set", "lo", "up")
    require([n for _, n in socket.if_nameindex()] == ["lo"])
    account = pwd.getpwnam("postgres")
    require(account.pw_uid != 0)
    pg = run("pg_config", "--bindir").decode().strip()
    cwd = Path(os.environ["HA_WORK"])
    require(cwd.parent == WORK and cwd.stat().st_dev != Path("/").stat().st_dev)
    os.chdir(cwd)
    run("mount", "--bind", ".", str(SANDBOX))
    os.chdir(SANDBOX)
    os.chown(".", account.pw_uid, account.pw_gid)
    os.setgroups([])
    os.setgid(account.pw_gid)
    os.setuid(account.pw_uid)
    os.umask(0o077)
    key = os.environ["HA_CONFIG_VAR"]
    os.environ.clear()
    os.environ.update(PATH=pg + os.pathsep + os.defpath, HOME=str(SANDBOX), TMPDIR=str(SANDBOX),
                      PGHOST=str(SANDBOX), PGUSER=account.pw_name, PGDATABASE="postgres",
                      PGDATA=str(SANDBOX / "cluster"), PGPORT=str(free_port()),
                      HA_DISPOSABLE=secrets.token_hex(), LANG="C", TZ="UTC",
                      TOKIO_WORKER_THREADS="4")
    Path("isolated").touch()
    return key


def free_port():
    with socket.socket() as s:
        s.bind((LOOP, 0))
        return s.getsockname()[1]


def certificate():
    from cryptography import x509
    from cryptography.hazmat.primitives.asymmetric import rsa
    from cryptography.hazmat.primitives import hashes, serialization
    now = dt.datetime.now(dt.timezone.utc)

    def issue(ca, name, authority=None):
        key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        subject = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, secrets.token_hex(8))])
        builder = (x509.CertificateBuilder().subject_name(subject)
                   .issuer_name(authority[0].subject if authority else subject)
                   .public_key(key.public_key()).serial_number(x509.random_serial_number())
                   .not_valid_before(now - dt.timedelta(minutes=1)).not_valid_after(now + dt.timedelta(hours=1))
                   .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True))
        if not ca:
            builder = builder.add_extension(x509.SubjectAlternativeName(
                [x509.IPAddress(ipaddress.ip_address(LOOP))]), critical=False)
        cert = builder.sign(authority[1] if authority else key, hashes.SHA256())
        Path(name).write_bytes(cert.public_bytes(serialization.Encoding.PEM))
        if not ca:
            Path("key").write_bytes(key.private_bytes(serialization.Encoding.PEM,
                                    serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
        return cert, key

    issue(False, "cert", issue(True, "ca"))
    os.environ["SSL_CERT_FILE"] = str(SANDBOX / "ca")
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain("cert", "key")
    return ctx


class Objects(http.server.BaseHTTPRequestHandler):
    """Minimal path-style S3 protocol fixture, not a signature or durability oracle."""
    values = {}
    down = False

    def log_message(self, *_):
        pass

    def reply(self, status, data=b""):
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Last-Modified", self.date_time_string())
        self.send_header("ETag", '"' + secrets.token_hex(8) + '"')
        self.end_headers()
        self.wfile.write(data)

    def handle_request(self):
        if self.down:
            return self.reply(403)
        path = urllib.parse.urlsplit(self.path)
        if not self.headers.get("Authorization"):
            return self.reply(403)
        if path.query and self.command == "GET":
            listing = xml.Element("ListBucketResult")
            xml.SubElement(listing, "IsTruncated").text = "false"
            return self.reply(200, xml.tostring(listing))
        if self.command == "PUT":
            if self.headers.get("If-None-Match") != "*" or path.path in self.values:
                return self.reply(412)
            self.values[path.path] = self.rfile.read(int(self.headers["Content-Length"]))
            return self.reply(200)
        if self.command == "DELETE":
            self.values.pop(path.path, None)
            return self.reply(204)
        if path.path not in self.values:
            return self.reply(404)
        data = self.values[path.path]
        if Path("damage").exists():
            data = bytes(v ^ 1 for v in data)
        self.reply(200, data)

    do_GET = do_PUT = do_DELETE = handle_request


class QuietServer(http.server.ThreadingHTTPServer):
    def handle_error(self, *_):
        pass


def start_database():
    run("pg_ctl", "-l", "database.log", "-w", "start", timeout=30)


def stop_database():
    run("pg_ctl", "-m", "fast", "-w", "stop", timeout=30)


def sql_file(path):
    run("psql", "-X", "-v", "ON_ERROR_STOP=on", input=path.read_bytes(), timeout=30)


def check_rust(*flags):
    result = sp.run(["./unit", *flags], capture_output=True, timeout=150)
    report = result.stdout + result.stderr
    for passed, failed, ignored in re.findall(rb'(\d+) passed; (\d+) failed; (\d+) ignored', report):
        print("passed, failed, ignored:", int(passed), int(failed), int(ignored), flush=True)
    if result.returncode:
        for loc in set(re.findall(rb'src/(?:store/ha/)?[a-z_]+\.rs:\d+', report)):
            print("location:", loc.decode(), flush=True)
        for fault in ("timed out", "certificate", "invalid", "syntax", "unknown", "connection",
                      "already exists", "error serializing", "not found", "permission", "assertion",
                      "runtime", "schema", "constraint", "unavailable", "pool", "error sending",
                      "error deserializing", "not supported", "conflict", "panicked", "cannot start a runtime", "cannot drop a runtime", "exception", "postgres", "deadlock", "tls", "object store", "bucket"):
            if fault.encode() in report.lower():
                print("category:", fault, flush=True)
        for code in set(re.findall(rb'SqlState\(E?([A-Z0-9]{5})\)', report)):
            print("database error class:", code[:2].decode(), flush=True)
    require(result.returncode == 0 and re.search(rb'[1-9]\d* passed; 0 failed', report))


def child():
    global WEB_HEADER
    WEB_HEADER = re.search(r'headers\(\)\.get\("([^"]+)"\).*?v != "([^"]+)"', (ROOT/"src/web.rs").read_text()).groups()
    key = sandbox()
    stage("local contracts")
    check_rust()
    stage("empty database")
    run("initdb", "--no-locale", "--encoding=UTF8", "--auth-local=trust", "--auth-host=reject")
    with Path("cluster/postgresql.conf").open("a") as f:
        f.write("\nlisten_addresses=''\nunix_socket_directories='" + str(SANDBOX) + "'\n")
        f.write("port=" + os.environ["PGPORT"] + "\n")
    start_database()
    try:
        sql_file(next(Path().glob("*initial.sql")))
        sql_file(Path("check.sql"))
        stage("object fixture")
        ctx = certificate()
        with QuietServer((LOOP, 0), Objects) as httpd:
            httpd.socket = ctx.wrap_socket(httpd.socket, server_side=True)
            threading.Thread(target=httpd.serve_forever, daemon=True).start()
            domain = ".".join(secrets.token_hex(8) for _ in range(2))
            os.environ.update(HA_ENDPOINT=urllib.parse.urlunsplit(("https", ":".join(
                (LOOP, str(httpd.server_port))), "", "", "")),
                HA_BUCKET=secrets.token_hex(12), HA_REGION=secrets.token_hex(6),
                AWS_ACCESS_KEY_ID=secrets.token_hex(), AWS_SECRET_ACCESS_KEY=secrets.token_hex(),
                HA_TEST_LOGIN=secrets.token_hex(8) + chr(64) + domain, HA_TEST_PASSWORD=secrets.token_hex())
            stage("migration, contention and ownership")
            check_rust("--ignored", "--exact", "store::ha::tests::isolated_replicas")
            stage("protocol replicas")
            replicas(key, domain)
            httpd.shutdown()
    finally:
        if Path("cluster/postmaster.pid").exists():
            stop_database()
    stage("clean shutdown")



def poll(test, seconds=25):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            if test():
                return
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(0.15)
    raise TimeoutError()


def request(app, action, data=None, session=None):
    conn = http.client.HTTPConnection(LOOP, app["web"], timeout=6)
    try:
        if data is None:
            conn.request("GET", "/" + action)
        else:
            headers = {"Content-Type": "application/json", WEB_HEADER[0]: WEB_HEADER[1]}
            if session:
                headers["Cookie"] = session
            conn.request("POST", "/api/" + action, json.dumps(data), headers)
        r = conn.getresponse()
        body = r.read()
        if data is None:
            require(not body and "no-store" in r.getheader("Cache-Control", ""))
        return r.status, r.getheader("Set-Cookie", "").split(";")[0]
    finally:
        conn.close()


def ready(app):
    require(app["process"].poll() is None)
    return request(app, "readyz")[0] == 200


def app_config(domain):
    ports = {}
    while len(set(ports.values())) != 5:
        ports = {name: free_port() for name in ("submission", "imap", "pop3", "web", "imaps")}
    conf = dict(**ports, bind=LOOP, smtp=0, hostname=domain, domains=[domain],
                cert="cert", key="key", data_dir=secrets.token_hex())
    pg = os.environ
    ha = dict(socket_dir=str(SANDBOX), database=pg["PGDATABASE"], role=pg["PGUSER"],
              pool_size=4, port=int(pg["PGPORT"]), endpoint=pg["HA_ENDPOINT"],
              bucket=pg["HA_BUCKET"], region=pg["HA_REGION"])

    def table(entries):
        return "".join(name + "=" + json.dumps(v) + "\n" for name, v in entries.items())

    path = Path(secrets.token_hex())
    path.write_text(table(conf) + "[ha]\n" + table(ha))
    return dict(**ports, config=str(path))


def launch(app, key):
    env = dict(os.environ)
    env[key] = app["config"]
    app["process"] = sp.Popen(["./server", "serve"], env=env,
                              stdout=sp.DEVNULL, stderr=sp.DEVNULL)
    poll(lambda: ready(app))


def replicas(key, domain):
    login = os.environ["HA_TEST_LOGIN"]
    password = os.environ["HA_TEST_PASSWORD"]
    credentials = dict(email=login, password=password)
    a, b = app_config(domain), app_config(domain)

    def submit(app):
        mail = email.message.EmailMessage()
        mail["From"] = mail["To"] = login
        mail["Subject"] = secrets.token_hex()
        mail.set_content(secrets.token_hex())
        with smtplib.SMTP(LOOP, app["submission"], local_hostname=domain, timeout=15) as client:
            client.login(login, password)
            require(not client.send_message(mail))
        return mail

    def select(app, count):
        with imaplib.IMAP4(LOOP, app["imap"], timeout=10) as client:
            client.login(login, password)
            status, data = client.select()
            require(status == "OK" and int(data[0]) == count)
            if count:
                status, data = client.fetch(str(count), "(RFC822)")
                require(status == "OK" and message["Subject"].encode() in data[0][1]
                        and message.get_content().strip().encode() in data[0][1])

    def tls_cert(app):
        ctx = ssl.create_default_context(cafile="ca")
        with socket.create_connection((LOOP, app["imaps"]), timeout=5) as tcp:
            with ctx.wrap_socket(tcp, server_hostname=LOOP) as tls:
                return tls.getpeercert(binary_form=True)

    try:
        env = dict(os.environ)
        env[key] = a["config"]
        stage("fail closed configuration")
        conf = Path(a["config"])
        original = conf.read_text()
        conf.write_text(original.split("[ha]")[0])
        require(sp.run(["./server", "ha-check"], env=env, capture_output=True).returncode != 0)
        conf.write_text(original.replace("https:", "http:"))
        require(sp.run(["./server", "ha-check"], env=env, capture_output=True).returncode != 0)
        conf.write_text(original)
        for op in ("ha-check", "ha-gc", "ha-export", "ha-verify"):
            stage("cli " + op.replace("-", " "))
            run("./server", op, env=env, timeout=60)
        require(sp.run(["./server", "ha-import"], env=env, capture_output=True, timeout=30).returncode != 0)
        stage("replica startup")
        launch(a, key)
        launch(b, key)
        stage("web session and revoke")
        status, session = request(a, "login", credentials)
        require(status == 200 and session)
        require(request(b, "me", {}, session)[0] == 200)
        require(request(b, "logout", {}, session)[0] == 200)
        require(request(a, "me", {}, session)[0] == 401)
        stage("submission across replicas")
        with imaplib.IMAP4(LOOP, b["imap"], timeout=15) as idle:
            idle.login(login, password)
            require(idle.select()[0] == "OK")
            tag = idle._new_tag()
            idle.send(tag + b" IDLE\r\n")
            require(idle.readline().startswith(b"+"))
            message = submit(a)
            require(b"EXISTS" in idle.readline().upper())
            idle.send(b"DONE\r\n")
            while not (response := idle.readline()).startswith(tag):
                require(response)
            require(b"OK" in response.upper())
        select(b, 1)
        stage("concurrent POP leases")
        with closing(poplib.POP3(LOOP, a["pop3"], timeout=10)) as left:
            left.user(login)
            left.pass_(password)
            require(left.stat()[0] == 1)
            with closing(poplib.POP3(LOOP, b["pop3"], timeout=10)) as right:
                right.user(login)
                try:
                    right.pass_(password)
                except poplib.error_proto:
                    pass
                else:
                    raise RuntimeError()
        stage("object outage")
        Objects.down = True
        poll(lambda: not ready(b))
        require(request(b, "livez")[0] == 200)
        try:
            submit(a)
        except smtplib.SMTPDataError as err:
            require(400 <= err.smtp_code < 500)
        else:
            raise RuntimeError()
        Objects.down = False
        poll(lambda: ready(a) and ready(b))
        select(b, 1)
        stage("database outage and pool recovery")
        stop_database()
        poll(lambda: not ready(a) and not ready(b))
        require(request(a, "livez")[0] == 200)
        began = time.monotonic()
        start_database()
        poll(lambda: ready(a) and ready(b), 45)
        print("recovery seconds:", int(time.monotonic() - began) + 1, flush=True)
        select(b, 1)
        stage("replica loss and restart")
        a["process"].kill()
        a["process"].wait(10)
        message = submit(b)
        launch(a, key)
        select(a, 2)
        stage("certificate reload")
        original = tls_cert(b)
        certificate()
        b["process"].send_signal(signal.SIGHUP)
        poll(lambda: tls_cert(b) != original)
        rotated = tls_cert(b)
        Path("key").write_bytes(b"")
        b["process"].send_signal(signal.SIGHUP)
        time.sleep(0.5)
        require(tls_cert(b) == rotated)
        stage("graceful drain")
        with imaplib.IMAP4(LOOP, a["imap"], timeout=10) as client:
            client.login(login, password)
            a["process"].terminate()
            time.sleep(0.3)
            require(client.noop()[0] == "OK")
        require(a["process"].wait(10) == 0)
        select(b, 2)
        b["process"].terminate()
        require(b["process"].wait(10) == 0)
    finally:
        for app in (a, b):
            proc = app.get("process")
            if proc and proc.poll() is None:
                proc.kill()
                proc.wait(10)



if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--child"]:
            child()
        elif not sys.argv[1:]:
            sys.exit(isolated())
        else:
            raise RuntimeError()
    except Exception as err:
        import traceback
        for tb in traceback.extract_tb(err.__traceback__):
            if tb.filename == __file__:
                print("test location:", tb.lineno)
        print("failed:", STAGE, type(err).__name__ if type(err).__module__ in
              ("builtins", "subprocess", "ssl", "smtplib", "imaplib", "poplib") else "integration",
              flush=True)
        sys.exit(1)
