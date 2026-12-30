'use strict';
const $ = (q,el=document) => el.querySelector(q);
const $$ = (q,el=document) => Array.from(el.querySelectorAll(q));
const root=$('#app'), dialog=$('#dialog'), admin=location.pathname==='/admin';
const esc = s=>String(s==null?'':s).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const paths={
 mail:'M3 4.5h18v15H3z M3 6l9 7 9-7',inbox:'M3 14l3-10h12l3 10v6H3z M3 14h5l2 3h4l2-3h5',
 lock:'M5 10h14v11H5z M8 10V7a4 4 0 0 1 8 0v3 M12 14v3',
 eye:'M2 12q10-15 20 0-10 15-20 0 M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0',
 write:'M13 5H5a2 2 0 0 0-2 2v12q0 2 2 2h12q2 0 2-2v-8 M16 5l3 3 M9 15l1-4 9-9 3 3-9 9z',
 send:'M22 2L2 10l8 3 3 9z M10 13L22 2',star:'M12 2l3 6.6 7 .9-5.2 5 1.4 7-6.2-3.6-6.2 3.6 1.4-7-5.2-5 7-.9z',
 draft:'M5 3h10l4 4v14H5z M14 3v5h5 M8 12h7 M8 16h5',archive:'M3 4h18v5H3z M5 9v11h14V9 M10 13h4',
 junk:'M8 3h8l5 5v8l-5 5H8l-5-5V8z M12 8v5 M12 16v.2',trash:'M3 6h18 M6 6l1 15h10l1-15 M9 6V3h6v3 M10 10v7 M14 10v7',
 folder:'M3 5h7l2 3h9v12H3z',plus:'M12 5v14 M5 12h14',x:'M6 6l12 12 M6 18L18 6',
 search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M15 15l6 6',refresh:'M20 10a8.3 8.3 0 1 0 0 5 M20 4v6h-6',
 user:'M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0 M4 21a8 7 0 0 1 16 0',
 users:'M13 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0 M2 21a7 7 0 0 1 14 0 M16 4a4 4 0 0 1 0 8 M18 15q4 1 4 6',
 board:'M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z',chev:'M9 5l7 7-7 7',back:'M15 5l-7 7 7 7',
 menu:'M3 5h18 M3 12h18 M3 19h18',logout:'M10 4H4v16h6 M15 7l5 5-5 5 M9 12h11',
 clip:'M20 11l-8 8A5.3 5.3 0 0 1 4.5 11.5L13 3a3.7 3.7 0 0 1 5.2 5.2l-8.3 8.3a2 2 0 0 1-2.8-2.8L15 6',
 reply:'M10 4L3 11l7 7v-4q7-1 11 5-1-10-11-11z',forward:'M14 4l7 7-7 7v-4q-7-1-11 5Q4 9 14 8z',
 move:'M21 11V7h-9l-2-3H3v16h8 M13 16h9 M18 12l4 4-4 4',
 download:'M4 16v4h16v-4 M12 3v12 M7 10l5 5 5-5',server:'M3 4h18v6H3z M3 14h18v6H3z M7 7h.3 M7 17h.3',
 clock:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0 M12 6v6l4 2',check:'M4 12l5 5L20 6',
 read:'M3 9l9-6 9 6v11H3z M3 9l9 6 9-6'
};
const icon=k=>`<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="${paths[k]}"/></svg>`;

const brand = `<div class="brand">
  <svg viewBox="0 0 32 32" aria-hidden="true">
    <path fill="currentColor" d="M0 4h32v24H0z"/>
    <path fill="none" stroke="var(--mark)" stroke-width="3" d="m0 6 16 12L32 6"/>
  </svg>ZyxMail</div>`;
const PAGE_SIZE = 50;
const folders = {
  INBOX: ['收件箱', 'inbox'], Starred: ['星标邮件', 'star'], Sent: ['已发送', 'send'],
  Drafts: ['草稿箱', 'draft'], Archive: ['归档', 'archive'], Junk: ['垃圾邮件', 'junk'], Trash: ['已删除', 'trash']
};
const pages = { users: ['用户管理', 'users'], jobs: ['投递队列', 'send'], server: ['服务配置', 'server'] };
const folderName = id => Object.hasOwn(folders, id) ? folders[id][0] : id;
const stamp = t => new Date(t * 1000).toLocaleString('zh-CN', { hour12: false });
function short(t) {
  const date = new Date(t * 1000), today = new Date();
  if (date.toDateString() === today.toDateString()) return date.toTimeString().slice(0, 5);
  const year = date.getFullYear() === today.getFullYear() ? '' : date.getFullYear() + '/';
  return year + (date.getMonth() + 1) + '/' + date.getDate();
}
function size(bytes) {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (bytes >= 1024 && i < units.length - 1) { bytes /= 1024; i++; }
  return Number(bytes.toFixed(i ? 2 : 0)) + ' ' + units[i];
}
const btn = (act, key, title, cls = '', arg = '') =>
  `<button type="button" class="${cls}" data-act="${act}" data-arg="${esc(arg)}">${key ? icon(key) : ''}${esc(title)}</button>`;
const ib = (act, key, title, arg = '', cls = '') =>
  `<button type="button" class="square ${cls}" data-act="${act}" data-arg="${esc(arg)}" title="${esc(title)}" aria-label="${esc(title)}">${icon(key)}</button>`;
const field = (title, name, value = '', type = 'text', attrs = '') =>
  `<label class="field">${title}<input name="${name}" type="${type}" value="${esc(value)}" ${attrs}></label>`;
const submit = (label = '保存', key = '') =>
  `<button type="submit" class="primary">${key ? icon(key) : ''}${label}</button>`;
const saveFooter = (label, key) => btn('close', '', '取消') + submit(label, key);
function meter(user) {
  const limit = user.quota_mb * 1024 * 1024;
  return `<div class="meter"><progress aria-label="容量使用" value="${user.used}" max="${limit}"></progress>
    <span>${size(user.used)} / ${size(limit)}</span></div>`;
}
function search(label) {
  return `<form role="search" class="search">
    <label for="query" class="sr-only">${label}</label>${icon('search')}
    <input id="query" type="search" autocomplete="off" placeholder="${label}">
    ${ib('clear', 'x', '清除筛选', '', 'clear')}</form>`;
}
function failure(text, retry) {
  return `<div class="feedback" role="alert">${esc(text)} ${btn(retry, 'refresh', '重试')}</div>`;
}
function empty(text, filtered = false) {
  return `<div class="empty" role="status">${text}${filtered ? btn('clear', '', '清除筛选') : ''}</div>`;
}

let info, me, stats, list;
let opened = null; // Selected message id, including while loading or retrying.
let current = null; // Only populated once the message has been read.
let box = 'INBOX', page = 'users', filter = '', query = '', offset = 0;
const chosen = new Set();
let viewRequest = 0, detailRequest = 0, searchTimer, pollTimer, toastTimer;
const narrow = matchMedia('(max-width: 1050px)');
const mobile = matchMedia('(max-width: 820px)');
const confirmBox = $('#confirm');
const toastBox = $('#toast');

// Chrome 99 has no dynamic viewport units. Track the visible height on mobile.
if (!CSS.supports('height', '100dvh')) {
  const viewport = document.documentElement;
  const fitViewport = () => viewport.style.setProperty('--viewport-height', viewport.clientHeight + 'px');
  fitViewport();
  window.addEventListener('resize', fitViewport);
}

// Measure the actual table area, which changes when the detail panel opens.
const tableLayout = new ResizeObserver(([{ target, contentRect }]) => {
  target.classList.toggle('table-compact', contentRect.width <= 680);
  target.classList.toggle('table-narrow', contentRect.width <= 420);
});

function syncScrollLock() {
  document.body.classList.toggle('scroll-locked', !!$('dialog[open], .expanded'));
}

function showModal(box) {
  box.showModal();
  syncScrollLock();
}
dialog.addEventListener('close', syncScrollLock);
confirmBox.addEventListener('close', syncScrollLock);

function toast(message, bad = false) {
  (dialog.open ? dialog : document.body).append(toastBox);
  toastBox.textContent = message;
  toastBox.classList.toggle('error', bad);
  toastBox.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { toastBox.hidden = true; }, 4000);
}

function confirmAction(title, message, action, danger = true) {
  if (confirmBox.open) return Promise.resolve(false);
  $('#confirm-title').textContent = title;
  $('#consequence').textContent = message;
  const accept = $('[value="accept"]', confirmBox);
  accept.textContent = action;
  accept.className = danger ? 'danger' : 'primary';
  confirmBox.returnValue = 'cancel';
  showModal(confirmBox);
  $('[value="cancel"]', confirmBox).focus();
  return new Promise(resolve => {
    confirmBox.onclose = () => resolve(confirmBox.returnValue === 'accept');
  });
}

async function api(act, params = {}) {
  const reading = ['me', 'list', 'admin', 'read', 'update-status'].includes(act);
  const uncertain = reading ? '读取失败，请稍后重试' : '操作结果未确认，请先刷新核实';
  let r;
  try {
    r = await fetch('/api/'+act,{method:'POST',headers:{'Content-Type':'application/json','X-Zyx':'1'},body:JSON.stringify(params)});
  } catch {
    throw Error(uncertain);
  }
  if (r.status === 401) {
    if (act === 'login') throw Error('邮箱或密码不正确，请重新输入');
    login();
    if (act !== 'me') toast('请重新登录', true);
    throw Error('请重新登录');
  }
  if (r.status === 413) throw Error('邮件过大，请减少附件或缩短正文');
  if (r.status === 429) throw Error('请求过于频繁，请稍后再试');
  if (r.status >= 500) throw Error(uncertain);
  const data = await r.json().catch(() => { throw Error(uncertain); });
  if (!r.ok) throw Error(data.error || '操作失败，请检查输入');
  return data;
}

function login() {
  tableLayout.disconnect();
  menu(false, false);
  me = info = stats = list = current = opened = null;
  viewRequest++;
  detailRequest++;
  clearInterval(pollTimer);
  clearTimeout(searchTimer);
  if (confirmBox.open) confirmBox.close('cancel');
  if (dialog.open) dialog.close();
  const title = admin ? '管理员登录' : '邮箱登录';
  document.title = title + ' · ZyxMail';
  root.innerHTML = `<header class="public-head">${brand}</header>
    <main class="entry"><form id="login" class="stack">
      <h1>${title}</h1>
      ${field('邮箱地址', 'email', '', 'email', 'autocomplete="username" required autofocus')}
      <label class="field">密码<span class="password">
        <input name="password" type="password" autocomplete="current-password" required>
        ${ib('eye', 'eye', '显示密码')}</span></label>
      <p role="alert" class="form-error" hidden></p>
      ${submit('登录')}
      <a href="${admin ? '/' : '/admin'}">${admin ? '返回邮箱登录' : '管理员入口'}${icon('chev')}</a>
    </form></main>`;
  $('#login input').focus();
}

async function boot() {
  try {
    info = await api('me');
  } catch {
    if (!$('#login')) {
      root.innerHTML = `<main class="entry">${failure('暂时无法连接服务', 'boot')}</main>`;
    }
    return;
  }
  me = info.user;
  if (admin && !me.admin) {
    root.innerHTML = `<main class="entry stack">${brand}<h1>仅限管理员访问</h1>
      <div class="actions"><a href="/">进入邮箱</a>${btn('logout', '', '切换账户')}</div></main>`;
    return;
  }
  box = 'INBOX';
  page = 'users';
  filter = query = '';
  offset = 0;
  chosen.clear();
  root.innerHTML = `<div class="shell ${admin ? 'console' : 'mail'}">
    <header class="top">
      ${ib('menu', 'menu', '展开导航', '', 'menu')}${brand}
      ${admin ? search('搜索用户名称或邮箱') : ''}
      ${admin ? btn('profile', 'user', '账户设置', 'account') : btn('compose', 'write', '写邮件', 'quick')}
    </header>
    <aside id="rail" aria-label="主导航">
      <div class="rail-head">${brand}${ib('menu', 'x', '收起导航', '', 'menu')}</div>
      ${admin ? '' : btn('compose', 'write', '写邮件', 'compose-link')}
      <nav aria-label="${admin ? '管理功能' : '邮件文件夹'}"></nav>
      <div class="rail-foot">
        ${admin ? '' : '<div class="usage"></div>'}
        ${me.admin ? `<a class="nav" href="${admin ? '/' : '/admin'}">${icon(admin ? 'mail' : 'board')}${admin ? '返回邮箱' : '管理后台'}</a>` : ''}
        ${admin ? '' : `<button type="button" data-act="profile" class="nav account">${icon('user')}<span class="clip">${esc(me.name || me.email)}</span>${icon('chev')}</button>`}
      </div>
    </aside>
    <div class="scrim" data-act="menu" hidden></div>
    <main class="workspace" id="workspace">
      <div class="list-view"><div class="heading"><h1 tabindex="-1"></h1><div class="actions">
        ${admin ? btn('new', 'plus', '添加用户', 'primary') : ib('edit-folder', 'write', '编辑文件夹')}
        ${ib('refresh', 'refresh', '刷新')}</div></div>
      ${admin ? '<dl class="metrics" hidden></dl>' : search('搜索发件人、收件人、主题或摘要')}
      <div class="tools"></div>
      <div class="notice" role="status"></div>
      <div class="split">
        <section class="results" aria-label="${admin ? '管理列表' : '邮件列表'}">
          <div class="rows"></div><div class="pages"></div>
        </section>
        ${admin ? '<article class="detail" tabindex="-1" aria-label="管理详情" hidden></article>' : ''}
      </div>
    </div>${admin ? '' : '<article class="message-view" aria-label="阅读邮件" tabindex="-1" hidden></article>'}
    </main></div>`;
  $('.top .menu').setAttribute('aria-controls', 'rail');
  $('.top .menu').setAttribute('aria-expanded', 'false');
  $('#query').oninput = () => searchChanged();
  if (admin) {
    tableLayout.disconnect();
    tableLayout.observe($('.results'));
  }
  navigate(admin ? page : box, false);
  if (!admin && messageId()) openMessage(messageId());
  if (!admin) pollTimer = setInterval(() => {
    if (me && !document.hidden && !dialog.open && !chosen.size && !opened && !searchTimer && !$('.notice').textContent) refresh(true);
  }, 30000);
}

function menu(show, restore = true) {
  const rail = $('#rail');
  if (!rail) return;
  $('.shell').classList.toggle('expanded', show);
  $('.scrim').hidden = !show;
  $('.top .menu').setAttribute('aria-expanded', String(show));
  syncScrollLock();
  if (show) $('.menu', rail).focus();
  for (const region of [$('.top'), $('#workspace')]) {
    if ('inert' in region) region.inert = show;
    else if (show) region.setAttribute('aria-hidden', 'true');
    else region.removeAttribute('aria-hidden');
  }
  if (!show && restore && mobile.matches) $('.top .menu').focus();
}
mobile.onchange = () => menu(false, false);

// Old Chromium ignores inert. Guard focus even when a refresh replaces controls.
if (!('inert' in HTMLElement.prototype)) {
  document.addEventListener('focusin', e => {
    if (e.target.closest('.expanded .top, .expanded #workspace')) $('#rail .menu').focus();
  });
}

function sidebar() {
  const navList = $('nav');
  function nav(id, title, key, count) {
    const active = (admin ? page : box) === id;
    return `<button type="button" class="nav" data-act="navigate" data-arg="${esc(id)}" ${active ? 'aria-current="page"' : ''}>
      ${icon(key)}<span>${esc(title)}</span>${count ? `<b>${count}</b>` : ''}</button>`;
  }
  if (admin) {
    redraw(navList, '<h2>邮箱管理</h2>' + nav('users', ...pages.users) + nav('jobs', ...pages.jobs, stats?.jobs.length)
      + '<h2>系统</h2>' + nav('server', ...pages.server));
    return;
  }
  const custom = me.folders.filter(id => !Object.hasOwn(folders, id));
  redraw(navList, Object.entries(folders).map(([id, item]) => {
    const count = id === 'Starred' ? list?.star : list?.counts[id]?.[id === 'Drafts' ? 0 : 1];
    return nav(id, ...item, count);
  }).join('') + `<div class="group"><h2>我的文件夹</h2>${ib('folder', 'plus', '新建文件夹')}</div>`
    + custom.map(id => nav(id, id, 'folder', list?.counts[id]?.[1])).join(''));
  $('.usage').innerHTML = '<span>邮箱容量</span>' + meter(me);
}

function navigate(id, focus = true) {
  if (!admin && opened) {
    history.replaceState(null, '', location.pathname);
    showList(false);
  }
  menu(false, false);
  detailRequest++;
  if (admin) page = id;
  else box = id;
  const title = admin ? pages[id][0] : folderName(id);
  document.title = title + ' · ZyxMail';
  $('.heading h1').textContent = title;
  if (focus) {
    window.scrollTo(0, 0);
    $('.heading h1').focus({ preventScroll: true });
  }
  if (admin) {
    $('[data-act="new"]').hidden = page !== 'users';
    $('.search').hidden = page === 'server';
    const label = page === 'users' ? '搜索用户名称或邮箱' : '搜索发件人或收件人';
    $('#query').placeholder = $('.search label').textContent = label;
  } else {
    $('[data-act="edit-folder"]').hidden = Object.hasOwn(folders, id);
  }
  sidebar();
  clearFilter();
  if (admin && !stats) refresh();
}

// Keep focus on the same control across list updates, including background refreshes.
function redraw(container, html) {
  const focus = document.activeElement;
  const id = container.contains(focus) ? focus.dataset : null;
  container.innerHTML = html;
  if (!id) return;
  const next = $$('button, a, input', container).find(el =>
    ['act', 'arg', 'pick', 'mail', 'tab'].every(key => id[key] === el.dataset[key]));
  next?.focus({ preventScroll: true });
}

function clearFilter() {
  $('#query').value = '';
  filter = '';
  searchChanged(true);
}

function searchChanged(immediate = false) {
  if (!admin && !opened) detailRequest++;
  query = $('#query').value.trim();
  $('.clear').hidden = !query && !filter;
  offset = 0;
  chosen.clear();
  if (admin) {
    closeDetail(false);
    if (stats) renderAdmin();
    return;
  }
  clearTimeout(searchTimer);
  viewRequest++;
  list = null;
  $('.pages').replaceChildren();
  $('.rows').replaceChildren();
  $('.notice').textContent = '正在加载邮件…';
  renderTools();
  if (immediate) refresh();
  else searchTimer = setTimeout(() => refresh(), 250);
}

async function refresh(quiet = false) {
  clearTimeout(searchTimer);
  searchTimer = null;
  const ticket = ++viewRequest;
  const notice = $('.notice');
  if (!notice || !me) return;
  if (!quiet) notice.textContent = '正在加载…';
  try {
    if (admin) {
      const data = await api('admin');
      if (ticket !== viewRequest) return;
      stats = data;
      renderAdmin();
    } else {
      const data = await api('list', { folder: box, star: box === 'Starred', q: query, offset, unread: filter === 'unread' });
      if (ticket !== viewRequest) return;
      if (offset && !data.items.length) {
        offset = Math.max(0, Math.ceil(data.total / PAGE_SIZE) - 1) * PAGE_SIZE;
        return refresh();
      }
      list = data;
      me = list.user;
      for (const id of chosen) if (!list.items.some(m => m.uid === id)) chosen.delete(id);
      renderMail();
    }
    notice.replaceChildren();
    sidebar();
  } catch (e) {
    if (ticket === viewRequest) notice.innerHTML = failure(e.message, 'refresh');
  }
}

function tabs(items) {
  return `<div class="tabs" role="group" aria-label="状态筛选">${items.map(([id, title]) =>
    `<button type="button" data-act="filter" data-arg="${id}" aria-pressed="${filter === id}">${esc(title)}</button>`
  ).join('')}</div>`;
}
function pagination(total, count) {
  const pages = $('.pages');
  pages.hidden = total <= PAGE_SIZE;
  redraw(pages, pages.hidden ? '' : `<span>${offset + 1}–${offset + count} / ${total}</span>
    ${offset ? ib('prev', 'back', '上一页') : ''}${offset + count < total ? ib('next', 'chev', '下一页') : ''}`);
}
function renderTools() {
  const tools = $('.tools');
  const count = chosen.size;
  const all = `<label class="pick" title="全选当前页">
    <input type="checkbox" id="all" aria-label="全选当前页" ${list?.items.length ? '' : 'disabled'}></label>`;
  const bulk = `<b>已选 ${count}</b>${ib('seen', 'read', '标记已读')}${ib('unread', 'mail', '标记未读')}
    ${ib('move', 'move', '移动到文件夹')}${ib('trash', 'trash', box === 'Trash' ? '永久删除' : '移到已删除', '', 'error')}`;
  const summary = list ? `<span class="total">${list.total} 封</span>` : '';
  redraw(tools, all + (count ? bulk : tabs([['', '全部'], ['unread', '未读']]) + summary));
  $('#all').checked = !!count && count === list?.items.length;
  $('#all').indeterminate = !!count && !$('#all').checked;
}

function starButton(m) {
  const on = !!(m.flags & 2);
  return ib(on ? 'unstar' : 'star', 'star', on ? '取消星标' : '添加星标', m.uid, on ? 'star on' : 'star');
}
function letter(m) {
  const recipient = ['Sent', 'Drafts'].includes(m.folder);
  const title = recipient ? m.to || '未填写收件人' : m.name || m.from || '未知发件人';
  const unread = !(m.flags & 1);
  const draft = m.folder === 'Drafts';
  const id = Number(m.uid);
  const tag = draft ? 'button' : 'a';
  const link = draft ? 'type="button" data-act="draft"' : `href="#/read/${id}"`;
  return `<li class="letter ${unread ? 'unread' : ''} ${chosen.has(id) ? 'selected' : ''}">
    <label class="pick"><input type="checkbox" data-pick="${id}" aria-label="选择邮件" ${chosen.has(id) ? 'checked' : ''}></label>
    ${starButton(m)}
    <${tag} ${link} class="summary" data-mail="${id}">
      <span class="sender clip"><span class="sr-only">${unread ? '未读' : '已读'}</span>${esc(title)}</span>
      <span class="excerpt"><span class="subject clip">${esc(m.subject || '（无主题）')}</span>
        <span class="preview clip">${esc(m.preview)}</span></span>
      ${m.attachments ? `<span class="attachment" title="有附件">${icon('clip')}<span class="sr-only">有附件</span></span>` : ''}
      <time title="${stamp(m.at)}">${short(m.at)}</time>
    </${tag}>
  </li>`;
}
function renderMail() {
  renderTools();
  const filtered = !!(query || filter);
  const html = list.items.length ? `<ul class="letters">${list.items.map(letter).join('')}</ul>`
    : empty(query ? '没有匹配的邮件' : filter ? '没有未读邮件' : '暂无邮件', filtered);
  redraw($('.rows'), html);
  pagination(list.total, list.items.length);
}

// Mail has its own history entry. The hidden list owns the search, pagination and selection.
const messageId = () => Number(location.hash.match(/^#\/read\/(\d+)$/)?.[1]) || null;
let listScroll = 0;

function enterMessage(id) {
  history.pushState({ fromList: true }, '', '#/read/' + id);
  openMessage(id);
}
function backToList() {
  if (history.state?.fromList) history.back();
  else {
    history.replaceState(null, '', location.pathname);
    showList();
  }
}
window.addEventListener('popstate', () => {
  if (admin || !me) return;
  const id = messageId();
  if (id) openMessage(id);
  else if (opened) showList();
});
function showList(restore = true) {
  const previous = opened;
  detailRequest++;
  opened = current = null;
  $('.message-view').hidden = true;
  $('.message-view').replaceChildren();
  $('.list-view').hidden = false;
  document.title = folderName(box) + ' · ZyxMail';
  if (!restore) return;
  const focus = $(`[data-mail="${previous}"]`) || $('.heading h1');
  focus.focus({ preventScroll: true });
  window.scrollTo(0, listScroll);
  if (focus.matches('h1') && listScroll > 0) {
    const visible = $$('.summary').find(row => row.getBoundingClientRect().top >= 0);
    visible?.focus({ preventScroll: true });
  }
}
async function openMessage(id) {
  const ticket = ++detailRequest;
  const view = $('.message-view');
  if (!opened) listScroll = window.scrollY;
  opened = id;
  current = null;
  $('.list-view').hidden = true;
  view.hidden = false;
  view.innerHTML = btn('back', 'back', '返回列表') + '<p role="status">正在打开邮件…</p>';
  document.title = '阅读邮件 · ZyxMail';
  window.scrollTo(0, 0);
  $('[data-act="back"]', view).focus({ preventScroll: true });
  try {
    const data = await api('read', { uid: id });
    if (ticket !== detailRequest) return;
    current = data;
    // A link opened in another tab has no previous list to return to.
    if (!history.state?.fromList && data.meta.folder !== box) {
      box = data.meta.folder;
      $('.heading h1').textContent = folderName(box);
      $('[data-act="edit-folder"]').hidden = Object.hasOwn(folders, box);
    }
    const focusBack = view.contains(document.activeElement);
    renderMessage();
    if (focusBack) $('[data-act="back"]', view).focus({ preventScroll: true });
    refresh(true);
  } catch (e) {
    if (ticket === detailRequest) {
      view.innerHTML = btn('back', 'back', '返回列表') + failure(e.message, 'retry-read');
      $('[data-act="retry-read"]', view).focus();
    }
  }
}
async function openDraft(id) {
  const ticket = ++detailRequest;
  $('.notice').textContent = '正在打开草稿…';
  try {
    const data = await api('read', { uid: id });
    if (ticket !== detailRequest || dialog.open || !list?.items.some(m => m.uid === id)) return;
    compose('draft', data);
    refresh(true);
  } finally {
    if (ticket === detailRequest) $('.notice').replaceChildren();
  }
}

function authSummary(auth) {
  if (!auth) return '';
  const labels = {
    pass: '通过', fail: '未通过', softfail: '软失败', neutral: '中性',
    temperror: '临时错误', permerror: '永久错误', none: '无结果'
  };
  const label = value => labels[value] || '未判定';
  const dkim = auth.dkim.map(label).join(' / ') || '未判定';
  return `<div class="auth-summary" title="域名认证结果不代表邮件内容安全">
    <span>SPF · ${label(auth.spf)}</span><span>DKIM · ${dkim}</span>
    <span class="${auth.dmarc === 'fail' ? 'error' : ''}">DMARC · ${label(auth.dmarc)}</span></div>`;
}

function renderMessage() {
  const { meta: m, body, files } = current;
  const id = Number(m.uid);
  const filesHtml = files.map(f => `<a class="file" download href="/file/${id}/${Number(f.index)}">
    ${icon('clip')}<span>${esc(f.name)}</span><small>${size(f.size)}</small>${icon('download')}</a>`).join('');
  const details = `<details class="envelope"><summary>邮件详情</summary>
    <dl class="properties">
      <dt>发件人</dt><dd>${esc(m.from)}</dd>
      <dt>收件人</dt><dd>${esc(m.to || '未显示')}</dd>
      ${m.cc ? `<dt>抄送</dt><dd>${esc(m.cc)}</dd>` : ''}
      <dt>文件夹</dt><dd>${esc(folderName(m.folder))}</dd>
    </dl>${authSummary(m.auth)}</details>`;
  const toolbar = `<div class="reader-tools">
    ${btn('back', 'back', '返回列表')}
    <div class="actions">
      ${btn('reply', 'reply', '回复')}${btn('forward', 'forward', '转发')}
      ${m.folder === 'Archive' ? '' : ib('archive', 'archive', '归档')}
      ${ib('move', 'move', '移动到文件夹')}${ib('unread', 'mail', '标记未读')}
      <a class="square" aria-label="下载原文" title="下载原文" download href="/file/${id}/raw">${icon('download')}</a>
      ${ib('trash', 'trash', m.folder === 'Trash' ? '永久删除' : '移到已删除', '', 'error')}
    </div></div>`;
  const view = $('.message-view');
  view.innerHTML = `${toolbar}
    <div class="subject-line"><h1>${esc(m.subject || '（无主题）')}</h1>${starButton(m)}</div>
    <div class="sender-info"><strong>${esc(m.name || m.from || '未知发件人')}</strong><time>${stamp(m.at)}</time></div>
    ${details}
    <div class="message-body">${esc(body || '（无正文）')}</div>
    ${files.length ? `<section class="files"><h2>附件（${files.length}）</h2>${filesHtml}</section>` : ''}
    <div class="actions">${btn('reply', 'reply', '回复', 'primary')}${btn('forward', 'forward', '转发')}</div>`;
}

async function change(op, ids, folder) {
  const active = current && ids.includes(current.meta.uid) ? current : null;
  await api('change', { op, ids, folder });
  if (active && active === current) {
    if (op === 'star' || op === 'unstar') {
      const m = active.meta;
      m.flags = op === 'star' ? m.flags | 2 : m.flags & ~2;
      $('.message-view .star').outerHTML = starButton(m);
      $('.message-view .star').focus({ preventScroll: true });
    } else if (op !== 'seen') backToList();
  }
  if (!['star', 'unstar'].includes(op)) chosen.clear();
  await refresh(true);
}

let onSubmit, dirty = false;
function modal(title, body, foot = '', action = null, kind = '') {
  dirty = false;
  onSubmit = action;
  document.body.append(toastBox);
  dialog.className = kind;
  dialog.innerHTML = `<form>
    <div class="dialog-title"><h2 id="dialog-title">${esc(title)}</h2>${ib('close', 'x', '关闭')}</div>
    <div class="form-body stack">${body}</div>
    <p class="form-error" role="alert" hidden></p>
    ${foot ? `<div class="actions end footer">${foot}</div>` : ''}
  </form>`;
  if (!dialog.open) showModal(dialog);
  ($('[autofocus],input:not([readonly]),select', dialog) || $('[data-act="close"]', dialog)).focus();
}
async function closeDialog() {
  if (dialog.querySelector('[aria-busy="true"]')) return;
  if (dirty && !await confirmAction('放弃编辑', '邮件有未保存的更改，关闭后将丢失这些更改。', '放弃更改')) return;
  dialog.close();
}
dialog.oncancel = e => { e.preventDefault(); closeDialog(); };
dialog.onclose = () => {
  if (dialog.open) return;
  dirty = false;
  onSubmit = null;
  document.body.append(toastBox);
  dialog.replaceChildren();
};
dialog.oninput = () => { if (dialog.classList.contains('compose')) dirty = true; };

function profile() {
  modal('账户设置', `<div class="stack compact"><strong>${esc(me.name || me.email)}</strong>
    ${me.name ? `<span>${esc(me.email)}</span>` : ''}${meter(me)}</div>
    <div class="stack compact">${btn('settings', 'server', '客户端设置')}${btn('password', 'lock', '修改密码')}
    ${btn('logout', 'logout', '退出登录', 'error')}</div>`);
}
function ports() {
  return `<dl class="properties"><dt>邮件服务器</dt><dd>${esc(info.hostname)}</dd>
    ${Object.entries(info.ports).map(([key, value]) => `<dt>${esc(key)}</dt><dd>${esc(value || '—')}</dd>`).join('')}
    <dt>邮件上限</dt><dd>${info.max} MB（含附件编码）</dd></dl>
    <p class="muted">登录名为完整邮箱地址。带 S 后缀的协议使用隐式 TLS；${info.tls ? '其余邮件端口可升级到 TLS。' : '当前未配置 TLS，仅限本机。'}</p>`;
}
function changePassword() {
  modal('修改密码', field('原密码', 'current', '', 'password', 'required autocomplete="current-password"')
    + field('新密码（至少 10 位）', 'password', '', 'password', 'required minlength="10" autocomplete="new-password"'),
  saveFooter(), async data => {
    await api('password', data);
    login();
    toast('密码已更新，请重新登录');
  });
}

function editFolder(id) {
  modal(id ? '编辑文件夹' : '新建文件夹', field('文件夹名称', 'new', id, 'text', 'required maxlength="60"'),
    (id ? btn('drop-folder', '', '删除文件夹', 'error first', id) : '') + saveFooter(), async data => {
      await api('folder', { old: id, new: data.new });
      dialog.close();
      navigate(data.new);
    });
}
function moveMail(ids) {
  const from = current ? current.meta.folder : box;
  const options = me.folders.filter(f => f !== from).map(f => `<option value="${esc(f)}">${esc(folderName(f))}</option>`);
  modal('移动邮件', `<label class="field">目标文件夹<select name="folder" required>${options.join('')}</select></label>`,
    saveFooter('移动'), async data => {
      await change('move', ids, data.folder);
      dialog.close();
    });
}

function readFile(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve({ name: file.name, data: reader.result.split(',')[1] });
    reader.onerror = () => reject(Error('无法读取附件'));
    reader.readAsDataURL(file);
  });
}

function compose(mode, source = current) {
  const m = source?.meta, draft = mode === 'draft', reply = mode === 'reply', forward = mode === 'forward';
  const files = draft ? [...source.files] : [];
  const cc = draft && (m.cc || source.bcc);
  const to = draft ? m.to : reply ? source.reply || m.from : '';
  const subject = draft ? m.subject : reply ? 'Re: ' + m.subject : forward ? 'Fwd: ' + m.subject : '';
  const body = draft ? source.body : reply || forward ?
    '\n\n' + (forward ? '---------- 转发邮件 ----------\n' : '') + stamp(m.at) + ' ' + m.from + '：\n'
    + source.body.split('\n').map(line => '> ' + line).join('\n') : '';

  async function send(data, save) {
    if (!save && ![data.to, data.cc, data.bcc].some(address => address.trim())) {
      throw Error('请至少填写一个收件人、抄送或密送地址');
    }
    if (files.reduce((sum, f) => sum + f.size, 0) > info.max * 1024 * 1024) throw Error('附件过大，请移除部分附件');
    data.draft = draft ? m.uid : null;
    data.reply = reply ? source.mid || '' : '';
    data.files = await Promise.all(files.filter(f => f instanceof File).map(readFile));
    data.keep = files.filter(f => !(f instanceof File)).map(f => f.index);
    const result = await api(save ? 'draft' : 'send', data);
    dialog.close();
    toast(save ? '草稿已保存' : result.queued ? '已提交，外部邮件排队投递中' : '邮件已送达');
    await refresh(true);
  }
  modal(draft ? '编辑草稿' : reply ? '回复邮件' : forward ? '转发正文' : '写邮件',
    `<div class="to-field">${field('收件人', 'to', to, 'text', 'autocomplete="off"')}
      <button type="button" data-act="cc" aria-controls="copies" aria-expanded="${!!cc}">抄送 / 密送</button></div>
    <div id="copies" class="stack" ${cc ? '' : 'hidden'}>
      ${field('抄送', 'cc', draft ? m.cc : '')}${field('密送', 'bcc', draft ? source.bcc : '')}</div>
    ${field('主题', 'subject', subject, 'text', 'maxlength="500"')}
    <label class="field">正文<textarea name="body" rows="9">${esc(body)}</textarea></label>
    <div class="files" id="uploads" hidden></div><input type="file" id="upload" multiple hidden>`,
    `${btn('attach', 'clip', '添加附件', 'first')}<button type="submit" value="draft">存草稿</button>${submit('发送', 'send')}`,
    (data, trigger) => send(data, trigger?.value === 'draft'), 'compose');
  const form = $('form', dialog);

  $('[value="draft"]', form).formNoValidate = true;
  if (reply || draft) {
    form.elements.body.focus();
    form.elements.body.setSelectionRange(0, 0);
  }
  const uploads = $('#uploads');
  function showFiles() {
    uploads.hidden = !files.length;
    uploads.innerHTML = files.map((f, i) => `<div class="file">${icon('clip')}<span>${esc(f.name)}</span>
      <small>${size(f.size)}</small>${ib('remove-file', 'x', '移除此附件', i)}</div>`).join('');
  }
  $('#upload').onchange = e => {
    files.push(...e.target.files);
    e.target.value = '';
    dirty = true;
    showFiles();
  };
  uploads.onclick = e => {
    const button = e.target.closest('[data-act="remove-file"]');
    if (!button) return;
    files.splice(+button.dataset.arg, 1);
    dirty = true;
    showFiles();
    $('[data-act="attach"]').focus();
  };
  showFiles();
}

function updateCard(status) {
  const modes = { off: '已关闭', check: '仅检查', manual: '确认后安装', auto: '自动安装' };
  const phases = {
    idle: '等待首次检查', unavailable: '此构建或平台不支持更新', checking: '正在检查稳定版…',
    current: '无需更新', available: '发现新版本', installing: '正在校验并安装，服务将重启…',
    check_failed: '检查失败，请稍后重试', install_failed: '更新失败，保留原版本，请检查安装权限和发布包'
  };
  const busy = ['checking', 'installing'].includes(status.phase);
  const enabled = status.mode !== 'off' && status.phase !== 'unavailable';
  const action = status.mode === 'auto' ? '检查并更新' : '检查更新';
  const note = status.mode === 'off' ? '可在服务配置中启用，重启后生效。' : phases[status.phase];
  return `<h2>软件更新</h2>
    <dl class="properties"><dt>更新模式</dt><dd>${modes[status.mode] || '未知'}</dd>
    <dt>当前版本</dt><dd>${esc(status.current)}</dd>
    ${status.latest ? `<dt>最新稳定版</dt><dd>${esc(status.latest)}</dd>` : ''}
    ${status.checked_at ? `<dt>上次检查</dt><dd>${stamp(status.checked_at)}</dd>` : ''}</dl>
    <p role="status">${esc(note)}</p>
    ${enabled && !busy ? `<div class="actions">${btn('check-update', 'refresh', action)}
    ${status.mode === 'manual' && status.phase === 'available' ? btn('install-update', '', '安装并重启', 'primary') : ''}</div>` : ''}`;
}
function showUpdate(panel, status) {
  if (!panel?.isConnected) return;
  stats.update = status;
  panel.innerHTML = updateCard(status);
  if (!['checking', 'installing'].includes(status.phase)) return;
  setTimeout(async () => {
    if (!panel.isConnected) return;
    try { showUpdate(panel, await api('update-status')); }
    catch {
      if (panel.isConnected) panel.innerHTML = failure('连接中断，服务可能正在重启', 'refresh');
    }
  }, 2000);
}
async function requestUpdate(action) {
  const panel = $('#software-update');
  const status = stats.update;
  const install = action === 'install-update';
  if (install || status.mode === 'auto') {
    const note = install ? '安装新版本后将重启服务。' : '若发现新版本将自动安装并重启服务。';
    if (!await confirmAction('更新服务', note + '当前连接可能中断。', install ? '安装并重启' : '检查并更新', false)) return;
  }
  const result = await api(action, install ? { version: status.latest } : {});
  if (!panel.isConnected) return;
  showUpdate(panel, result);
}

function serverSettings() {
  const auth = { off: '未启用', monitor: '仅记录', enforce: '强制执行' }[stats.inbound_auth];
  return `<section class="stack"><h2>邮件服务</h2><dl class="properties">
    <dt>运行时间</dt><dd>${Math.floor(stats.uptime / 3600)} 小时 ${Math.floor(stats.uptime / 60) % 60} 分钟</dd>
    <dt>托管域名</dt><dd>${info.domains.map(esc).join('、')}</dd>
    <dt>外发方式</dt><dd>${esc(stats.route)}</dd>
    <dt>入站认证</dt><dd>SPF / DKIM / DMARC · ${auth || '未知'}</dd>
    <dt>签名域名</dt><dd>${stats.dkim.map(esc).join('、') || '未配置'}</dd></dl>
    <p class="muted">签名域名仅表示密钥已加载，不代表 DNS 已生效。服务参数在配置文件中修改，重启后生效。</p>
    <h2>客户端设置</h2>${ports()}</section>`;
}

let selected = null;
const userStatus = u => u.disabled ? '<span class="warn">已停用</span>' : '<span class="good">正常</span>';
const jobStatus = job => job.next ? '待投递' : '<span class="warn">已暂停</span>';
const role = u => u.admin ? '管理员' : '普通用户';
const rowKey = row => page === 'users' ? row.email : row.id;
function adminRow(row) {
  const user = page === 'users';
  const index = stats[page].indexOf(row);
  const active = rowKey(row) === selected;
  const label = user ? row.name || row.email : row.to;
  const secondary = user ? row.name && row.email : row.from;
  return `<tr class="${active ? 'selected' : ''}">
    <td><button type="button" data-act="detail" data-arg="${index}" aria-expanded="${active}" aria-controls="record">${esc(label)}</button>
      ${secondary ? `<small>${esc(secondary)}</small>` : ''}</td>
    <td>${user ? userStatus(row) : jobStatus(row)}</td>
    ${user ? `<td class="secondary">${role(row)}</td>
      <td class="secondary numeric">${size(row.used)}</td><td class="secondary numeric">${row.count}</td>
      <td>${btn('edit', '', '编辑', '', index)}</td>` :
    `<td class="secondary numeric">${row.tries}</td><td class="secondary">${row.next ? stamp(row.next) : '—'}</td>
      <td>${btn('retry', '', '重试', '', index)}</td>`}</tr>`;
}
function detailContent(row, index) {
  const user = page === 'users';
  const header = `<div class="dialog-title"><h2>${user ? '用户详情' : '投递详情'}</h2>${ib('close-detail', 'x', '关闭详情')}</div>`;
  if (user) {
    return `${header}<dl class="properties"><dt>邮箱</dt><dd>${esc(row.email)}</dd>
      <dt>显示名称</dt><dd>${esc(row.name || '—')}</dd>
      <dt>角色</dt><dd>${role(row)}</dd><dt>状态</dt><dd>${userStatus(row)}</dd>
      <dt>邮件数</dt><dd>${row.count}</dd>
      <dt>别名</dt><dd>${row.aliases.map(esc).join('、') || '无'}</dd></dl>
      ${meter(row)}${btn('edit', 'write', '编辑用户', '', index)}`;
  }
  return `${header}<dl class="properties">
    <dt>收件人</dt><dd>${esc(row.to)}</dd><dt>发件人</dt><dd>${esc(row.from)}</dd>
    <dt>状态</dt><dd>${jobStatus(row)}</dd><dt>重试次数</dt><dd>${row.tries}</dd>
    <dt>下次投递</dt><dd>${row.next ? stamp(row.next) : '—'}</dd></dl>
    ${row.error ? `<p class="error">${esc(row.error)}</p>` : ''}
    <div class="actions">${btn('retry', 'refresh', '重试', '', index)}${btn('cancel', '', '取消投递', 'error', index)}</div>`;
}
let tableScroll = 0;
function setDetailVisible(panel, visible) {
  panel.hidden = !visible;
  panel.parentElement.classList.toggle('has-detail', visible);
}
function closeDetail(restore = true) {
  selected = null;
  const panel = $('.detail');
  setDetailVisible(panel, false);
  panel.replaceChildren();
  const origin = $('[data-act="detail"][aria-expanded="true"]');
  origin?.setAttribute('aria-expanded', 'false');
  origin?.closest('tr').classList.remove('selected');
  if (origin && restore) {
    origin.focus({ preventScroll: true });
    window.scrollTo(0, tableScroll);
  }
}
function openDetail(index) {
  const row = stats[page][index];
  if (selected === rowKey(row)) return closeDetail();
  tableScroll = window.scrollY;
  closeDetail(false);
  selected = rowKey(row);
  const origin = $(`[data-act="detail"][data-arg="${index}"]`);
  origin.setAttribute('aria-expanded', 'true');
  origin.closest('tr').classList.add('selected');
  renderDetail(row);
  $('[data-act="close-detail"]').focus({ preventScroll: true });
  if (narrow.matches) $('.detail').scrollIntoView({ block: 'start' });
}
function renderDetail(row) {
  const panel = $('.detail');
  setDetailVisible(panel, true);
  panel.innerHTML = `<div class="stack">${detailContent(row, stats[page].indexOf(row))}</div>`;
}

function renderAdmin() {
  const { users, jobs } = stats;
  const tiles = [['邮箱账户', users.length], ['存储邮件', users.reduce((n, u) => n + u.count, 0)],
    ['已用空间', size(users.reduce((n, u) => n + u.used, 0))], ['待投递', jobs.length]];
  const metrics = $('.metrics');
  metrics.hidden = false;
  metrics.innerHTML = tiles.map(([title, value]) => `<div><dt>${title}</dt><dd>${value}</dd></div>`).join('');
  const panel = $('.detail');
  panel.id = 'record';
  $('.pages').hidden = true;
  $('.tools').hidden = page === 'server';
  if (page === 'server') {
    $('.rows').innerHTML = serverSettings();
    setDetailVisible(panel, true);
    panel.innerHTML = '<section class="stack" id="software-update"></section>';
    showUpdate($('#software-update'), stats.update);
    return;
  }
  const user = page === 'users';
  const options = user ? [['active', '正常'], ['disabled', '已停用']] : [['active', '待投递'], ['disabled', '已暂停']];
  redraw($('.tools'), tabs([['', '全部'], ...options]));
  const needle = query.toLowerCase();
  const results = stats[page].filter(row => {
    const inactive = user ? row.disabled : !row.next;
    if (filter && (filter === 'disabled') !== inactive) return false;
    const fields = user ? [row.name, row.email, ...row.aliases] : [row.from, row.to];
    return !needle || fields.some(value => value?.toLowerCase().includes(needle));
  });
  if (offset >= results.length) offset = Math.max(0, Math.ceil(results.length / PAGE_SIZE) - 1) * PAGE_SIZE;
  const slice = results.slice(offset, offset + PAGE_SIZE);
  const headers = user ? '<th class="secondary">角色</th><th class="secondary numeric">已用空间</th><th class="secondary numeric">邮件数</th>'
    : '<th class="secondary numeric">重试次数</th><th class="secondary">下次投递</th>';
  const filtered = !!(query || filter);
  const html = slice.length ? `<table><thead><tr><th>${user ? '用户' : '收件人'}</th><th>状态</th>${headers}<th>操作</th></tr></thead>
    <tbody>${slice.map(adminRow).join('')}</tbody></table>`
    : empty(filtered ? '没有匹配结果' : user ? '暂无用户' : '暂无待投递邮件', filtered);
  redraw($('.rows'), html);
  pagination(results.length, slice.length);
  const row = slice.find(row => rowKey(row) === selected);
  if (row) renderDetail(row);
  else closeDetail(false);
}

function editUser(index) {
  const u = index === '' ? null : stats.users[+index];
  const body = field('邮箱地址', 'email', u?.email, 'email', u ? 'readonly' : 'required')
    + field('显示名称', 'name', u?.name)
    + field(u ? '重设密码（留空不修改）' : '初始密码（至少 10 位）', 'password', '', 'password',
      (u ? '' : 'required ') + 'minlength="10" autocomplete="new-password"')
    + field('邮箱配额（MB）', 'quota_mb', u?.quota_mb || 1024, 'number', 'min="1" max="1000000" required')
    + field('邮箱别名（用逗号分隔）', 'aliases', (u?.aliases || []).join(', '))
    + `<div class="actions"><label><input type="checkbox" name="admin" ${u?.admin ? 'checked' : ''}>管理员</label>
      <label><input type="checkbox" name="disabled" ${u?.disabled ? 'checked' : ''}>停用账户</label></div>`;
  const remove = u?.disabled ? btn('remove', '', '永久删除', 'error first', index) : '';
  modal(u ? '编辑用户' : '添加用户', body, remove + saveFooter(), async data => {
    data.quota_mb = Number(data.quota_mb);
    data.disabled = !!data.disabled;
    data.admin = !!data.admin;
    await api(u ? 'edit' : 'create', data);
    dialog.close();
    toast('用户信息已保存');
    await refresh();
  });
}

function formError(form, message) {
  const error = $('.form-error', form);
  const field = form.id === 'login' ? form.elements.password :
    message.startsWith('请至少填写') ? form.elements.to : null;
  if (field && message) {
    const label = field.closest('label');
    label.after(error);
    error.id = 'field-error';
    field.setAttribute('aria-describedby', error.id);
  }
  error.textContent = message;
  error.hidden = !message;
}

document.addEventListener('submit', async e => {
  const form = e.target;
  if (form.method === 'dialog') return;
  e.preventDefault();
  if (form.matches('.search')) return searchChanged(true);
  if (form.getAttribute('aria-busy') === 'true') return;
  const data = Object.fromEntries(new FormData(form));
  const controls = $$('input,button,textarea,select', form).filter(control => !control.disabled);
  form.setAttribute('aria-busy', 'true');
  controls.forEach(control => { control.disabled = true; });
  formError(form, '');
  try {
    if (form.id === 'login') {
      await api('login', data);
      await boot();
    } else if (onSubmit) await onSubmit(data, e.submitter);
  } catch (err) {
    if (form.isConnected) formError(form, err.message);
  } finally {
    controls.forEach(control => { control.disabled = false; });
    form.removeAttribute('aria-busy');
    if (form.isConnected && !$('.form-error', form).hidden) {
      ($('[aria-describedby="field-error"]', form) || e.submitter)?.focus();
    }
  }
});
document.addEventListener('change', e => {
  const target = e.target;
  if (!list || (target.id !== 'all' && !target.dataset.pick)) return;
  if (target.id === 'all') {
    chosen.clear();
    if (target.checked) for (const m of list.items) chosen.add(m.uid);
  } else if (target.checked) chosen.add(+target.dataset.pick);
  else chosen.delete(+target.dataset.pick);
  renderMail();
});
document.addEventListener('keydown', e => {
  if (dialog.open || confirmBox.open) return;
  if (e.key === 'Tab' && $('.expanded')) {
    const stops = $$('#rail :is(a[href], button:enabled)').filter(el => el.getClientRects().length);
    const first = stops[0], last = stops.at(-1);
    if (first && document.activeElement === (e.shiftKey ? first : last)) {
      e.preventDefault();
      (e.shiftKey ? last : first).focus();
    }
    return;
  }
  if (e.key !== 'Escape') return;
  if ($('.expanded')) menu(false);
  else if (opened) backToList();
  else if (selected !== null) closeDetail();
});

async function perform(act, arg, button) {
  const ids = current ? [current.meta.uid] : [...chosen];
  switch (act) {
    case 'boot': return boot();
    case 'eye': {
      const input = $('#login [name="password"]');
      const show = input.type === 'password';
      input.type = show ? 'text' : 'password';
      button.title = show ? '隐藏密码' : '显示密码';
      button.setAttribute('aria-label', button.title);
      button.setAttribute('aria-pressed', String(show));
      return;
    }
    case 'menu': return menu(!$('.expanded'));
    case 'profile': menu(false); return profile();
    case 'settings': return modal('客户端设置', ports());
    case 'password': return changePassword();
    case 'logout':
      await api('logout');
      location.replace(location.pathname);
      return;
    case 'navigate': return navigate(arg);
    case 'refresh': return refresh();
    case 'filter':
      filter = arg;
      return searchChanged(true);
    case 'clear':
      clearFilter();
      $('#query').focus();
      return;
    case 'prev': case 'next':
      offset += act === 'next' ? PAGE_SIZE : -PAGE_SIZE;
      chosen.clear();
      window.scrollTo(0, 0);
      $('.heading h1').focus({ preventScroll: true });
      if (admin) {
        closeDetail(false);
        renderAdmin();
        return;
      }
      list = null;
      $('.rows').replaceChildren();
      $('.pages').replaceChildren();
      renderTools();
      return refresh();
    case 'back': return backToList();
    case 'retry-read': return openMessage(opened);
    case 'draft': return openDraft(+button.dataset.mail);
    case 'star': case 'unstar': return change(act, [+arg]);
    case 'seen': case 'unread': return change(act, ids);
    case 'archive': return change('move', ids, 'Archive');
    case 'trash':
      if ((current?.meta.folder || box) !== 'Trash') return change('move', ids, 'Trash');
      if (await confirmAction('永久删除邮件', `将从已删除文件夹中永久删除所选的 ${ids.length} 封邮件。此操作不可撤销。`, '永久删除')) {
        return change('delete', ids);
      }
      return;
    case 'move': return moveMail(ids);
    case 'edit-folder': return editFolder(box);
    case 'folder': menu(false); return editFolder('');
    case 'drop-folder':
      if (await confirmAction('删除文件夹', '仅可删除空文件夹，删除后无法恢复。', '删除文件夹')) {
        await api('folder', { old: arg });
        dialog.close();
        navigate('INBOX');
      }
      return;
    case 'compose': case 'reply': case 'forward': menu(false); return compose(act);
    case 'cc': {
      const copies = $('#copies');
      copies.hidden = !copies.hidden;
      button.setAttribute('aria-expanded', String(!copies.hidden));
      if (!copies.hidden) $('input', copies).focus();
      return;
    }
    case 'attach': return $('#upload').click();
    case 'close': return closeDialog();
    case 'detail': return openDetail(+arg);
    case 'close-detail': return closeDetail();
    case 'new': case 'edit': return editUser(arg);
    case 'remove':
      if (await confirmAction('永久删除用户', '将删除此停用账户及其全部邮件。此操作不可撤销。', '永久删除')) {
        await api('remove', { email: stats.users[+arg].email });
        dialog.close();
        await refresh();
      }
      return;
    case 'retry': case 'cancel': {
      const job = stats.jobs[+arg];
      if (act === 'cancel' && !await confirmAction('取消投递', '将从队列中移除此项，不再尝试投递。', '取消投递')) return;
      await api(act, { id: job.id });
      await refresh();
      return;
    }
    case 'check-update': case 'install-update': return requestUpdate(act);
  }
}

document.addEventListener('click', async e => {
  const link = e.target.closest('a[data-mail]');
  if (link && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey && e.button === 0) {
    e.preventDefault();
    enterMessage(+link.dataset.mail);
    return;
  }
  const button = e.target.closest('[data-act]');
  if (!button || button.ariaBusy === 'true' || button.disabled) return;
  button.setAttribute('aria-busy', 'true');
  try {
    await perform(button.dataset.act, button.dataset.arg || '', button);
  } catch (err) {
    if (me) toast(err.message, true);
  } finally {
    button.removeAttribute('aria-busy');
  }
});

history.scrollRestoration = 'manual';
boot();
