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
import hashlib
import math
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
                         sys.executable, __file__, "--child", *sys.argv[1:]], env=env, stderr=sp.DEVNULL)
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
    deny_create = False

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
            if self.deny_create:
                return self.reply(403)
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


def app_config(domain, socket_dir=SANDBOX):
    ports = {}
    while len(set(ports.values())) != 5:
        ports = {name: free_port() for name in ("submission", "imap", "pop3", "web", "imaps")}
    conf = dict(**ports, bind=LOOP, smtp=0, hostname=domain, domains=[domain],
                cert="cert", key="key", data_dir=secrets.token_hex())
    pg = os.environ
    ha = dict(socket_dir=str(socket_dir), database=pg["PGDATABASE"], role=pg["PGUSER"],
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


# Optional isolated rehearsal: three application processes, three physical
# PostgreSQL copies. All share a host; this is not a multi-zone RTO test.
def pg_value(node, sql):
    return run("psql", "-XAtqw", "-v", "ON_ERROR_STOP=1", env=node,
               input=sql.encode(), timeout=8).strip()


def pg_ctl(node, *args):
    require(os.getpid() == 1 and os.geteuid() != 0)
    require(Path(node["PGDATA"]).resolve().is_relative_to(SANDBOX.resolve()))
    run("pg_ctl", "-w", *args, env=node, timeout=35)


def pg_settings(node, text):
    with (Path(node["PGDATA"]) / "postgresql.conf").open("a") as cfg:
        cfg.write("\n" + text + "\n")


def follow(node, upstream):
    # Both the role and the local socket directory come from sandbox().
    conn = " ".join(name + "=" + upstream[var] for name, var in (
        ("host", "PGHOST"), ("port", "PGPORT"), ("user", "PGUSER")))
    pg_settings(node, f"primary_conninfo = '{conn}'\nrecovery_target_timeline = 'latest'")
    pg_ctl(node, "-l", str(Path(node["PGDATA"]).parent / "standby.log"), "start")
    poll(lambda: pg_value(node, "SELECT pg_is_in_recovery()") == b"t", 20)


def clone_standby(upstream, nodes):
    base = Path(tempfile.mkdtemp(dir=SANDBOX))
    data = base / "data"
    data.mkdir()
    node = dict(upstream, PGHOST=str(base), PGDATA=str(data))
    nodes.append(node)
    run("pg_basebackup", "--no-password", "--checkpoint=fast", "--wal-method=stream",
        "--pgdata=.", cwd=data, env=upstream, timeout=60)
    (data / "standby.signal").touch()
    pg_settings(node, f"unix_socket_directories = '{base}'")
    follow(node, upstream)
    return node


def synced(leader, count):
    # This is a controlled manual failover, not an election algorithm.
    sql = ("SELECT count(*) FROM pg_stat_replication "
           "WHERE state='streaming' AND sync_state='quorum'")
    poll(lambda: pg_value(leader, sql) == str(count).encode(), 30)
    require(pg_value(leader, "SHOW synchronous_commit") == b"on")


def route_to(route, node):
    # The previous writer is already stopped. Some mounted test volumes
    # do not support rename of symlinks; a short fail-closed gap is safe.
    route.unlink(missing_ok=True)
    route.symlink_to(node["PGHOST"], target_is_directory=True)
    require(route.resolve(strict=True) == Path(node["PGHOST"]).resolve())


def switch_database(leader, candidate, remaining, route, survivors):
    # Require a known replay point on both backups before stopping the writer.
    fence = pg_value(leader, "SELECT pg_current_wal_flush_lsn()")
    require(re.fullmatch(rb"[0-9A-F]+/[0-9A-F]+", fence))
    caught_up = "SELECT pg_last_wal_replay_lsn() >= '%s'::pg_lsn" % fence.decode()
    for follower in (candidate, remaining):
        poll(lambda: pg_value(follower, caught_up) == b"t", 20)
    pg_ctl(leader, "-m", "immediate", "stop")
    require(sp.run(["pg_ctl", "status"], env=leader, capture_output=True,
                   timeout=5).returncode == 3)
    poll(lambda: all(not ready(app) for app in survivors), 30)
    require(pg_value(candidate, caught_up) == b"t")
    pg_ctl(remaining, "-m", "fast", "stop")
    pg_ctl(candidate, "promote")
    poll(lambda: pg_value(candidate, "SELECT NOT pg_is_in_recovery()") == b"t", 15)
    follow(remaining, candidate)
    synced(candidate, 1)
    route_to(route, candidate)
    poll(lambda: all(ready(app) for app in survivors), 45)


def mailbox_check(app, login, password, expected):
    # Compare the entire mailbox, never print raw messages or fingerprints.
    with imaplib.IMAP4(LOOP, app["imap"], timeout=12) as client:
        client.login(login, password)
        status, counts = client.select()
        require(status == "OK" and int(counts[0]) == expected)
        validity = client.response("UIDVALIDITY")[1][0]
        require(validity and int(validity) > 0)
        result = []
        for seq in range(1, expected + 1):
            status, parts = client.fetch(str(seq), "(UID RFC822)")
            require(status == "OK" and isinstance(parts[0], tuple))
            header, body = parts[0]
            uid = re.search(rb"\bUID (\d+)\b", header)
            require(uid and body)
            result.append((int(uid[1]), hashlib.sha256(body).digest()))
        require(len({uid for uid, _ in result}) == expected)
        return validity, result


def stable_window(apps, session):
    # Observe readiness and shared login only, not a full protocol RTO.
    start = time.monotonic()
    while True:
        for app in apps:
            require(ready(app) and request(app, "me", {}, session)[0] == 200)
        elapsed = time.monotonic() - start
        if elapsed >= 60:
            return
        time.sleep(min(5, 60 - elapsed))


def failover(key, domain, credentials, submit, baseline_env):
    require(os.getpid() == 1 and os.geteuid() != 0 and Path.cwd() == SANDBOX)
    require([n for _, n in socket.if_nameindex()] == ["lo"])
    leader = os.environ.copy()
    require(Path(leader["PGHOST"]) == SANDBOX and Path(leader["PGDATA"]).parent == SANDBOX)
    require(pg_value(leader, "SHOW listen_addresses") == b"")
    login, password = credentials["email"], credentials["password"]
    nodes, apps = [leader], []
    try:
        stage("check stale export")
        run("./server", "ha-check", env=baseline_env, timeout=20)
        require(sp.run(["./server", "ha-verify"], env=baseline_env, capture_output=True,
                       timeout=30).returncode != 0)
        stage("replication setup")
        # Copy quorum settings into both physical backups. Activate only
        # once the first two followers have been provisioned.
        pg_settings(leader, "synchronous_commit = on\nsynchronous_standby_names = 'ANY 1 (*)'")
        followers = [clone_standby(leader, nodes) for _ in range(2)]
        pg_ctl(leader, "reload")
        synced(leader, 2)
        route = SANDBOX / "writer"
        route_to(route, leader)
        for _ in range(3):
            apps.append(app_config(domain, route))
            launch(apps[-1], key)
        status, session = request(apps[0], "login", credentials)
        require(status == 200 and session)
        stage("replicas baseline")
        stable_window(apps, session)
        count = 2  # two successful submissions in replicas()
        previous = mailbox_check(apps[0], login, password, count)
        stage("object write denied")
        Objects.deny_create = True
        try:
            try:
                submit(apps[1])
            except smtplib.SMTPDataError as error:
                require(400 <= error.smtp_code < 500)
            else:
                raise AssertionError
            require(all(ready(app) for app in apps))
        finally:
            Objects.deny_create = False
        require(mailbox_check(apps[2], login, password, count) == previous)

        for index, lost in enumerate(apps):
            stage("replication check")
            survivors = [app for app in apps if app is not lost]
            submit(lost)
            count += 1
            before = mailbox_check(survivors[0], login, password, count)
            require(before[0] == previous[0] and before[1][:-1] == previous[1])
            stage("primary switch")
            started = time.monotonic()
            lost["process"].kill()
            lost["process"].wait(10)
            candidate, remaining = followers
            switch_database(leader, candidate, remaining, route, survivors)
            leader = candidate
            stage("recovery check")
            require(mailbox_check(survivors[1], login, password, count) == before)
            submit(survivors[1])
            count += 1
            previous = mailbox_check(survivors[0], login, password, count)
            require(previous[0] == before[0] and previous[1][:-1] == before[1])
            with closing(poplib.POP3(LOOP, survivors[1]["pop3"], timeout=10)) as client:
                client.user(login)
                client.pass_(password)
                require(client.stat()[0] == count)
                client.quit()
            stable_window(survivors, session)
            print("local switch seconds", math.ceil(time.monotonic() - started), flush=True)
            stage("standby rejoin")
            followers = [remaining, clone_standby(leader, nodes)]
            synced(leader, 2)
            launch(lost, key)
            require(mailbox_check(lost, login, password, count) == previous)
            print("local switch passed", index + 1, flush=True)

        stage("offline export")
        for app in apps:
            app["process"].terminate()
        for app in apps:
            require(app["process"].wait(20) == 0)
        cfg = Path(apps[0]["config"])
        env = dict(os.environ)
        env[key] = str(cfg)
        for command in ("ha-check", "ha-export", "ha-verify"):
            run("./server", command, env=env, timeout=60)
        require(sp.run(["./server", "ha-export"], env=env, capture_output=True,
                       timeout=30).returncode != 0)
        run("./server", "ha-verify", env=env, timeout=60)
        # All shared processes and database writers stop before redb starts.
        pg_ctl(leader, "-m", "fast", "stop")
        for follower in followers:
            pg_ctl(follower, "-m", "fast", "stop")
        stage("offline recovery")
        cfg.write_text(cfg.read_text().split("[ha]")[0])
        launch(apps[0], key)
        require(mailbox_check(apps[0], login, password, count) == previous)
        apps[0]["process"].terminate()
        require(apps[0]["process"].wait(20) == 0)
        print("offline recovery passed", count, flush=True)
    finally:
        for app in apps:
            process = app.get("process")
            if process and process.poll() is None:
                process.kill()
                process.wait(10)
        for node in reversed(nodes):
            if (Path(node["PGDATA"]) / "postmaster.pid").exists():
                pg_ctl(node, "-m", "immediate", "stop")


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
        # The TLS reload exercise rotates the CA and deliberately breaks
        # the key. Restore the initial test trust chain for new processes.
        initial_tls = {p: p.read_bytes() for p in map(Path, ("ca", "cert", "key"))}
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
        if "--failover" in sys.argv:
            for path, content in initial_tls.items():
                path.write_bytes(content)
            failover(key, domain, credentials, submit, env)
    finally:
        for app in (a, b):
            proc = app.get("process")
            if proc and proc.poll() is None:
                proc.kill()
                proc.wait(10)



if __name__ == "__main__":
    try:
        if sys.argv[1:] in (["--child"], ["--child", "--failover"]):
            child()
        elif sys.argv[1:] in ([], ["--failover"]):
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
