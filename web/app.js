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
const brand='<div class="brand"><svg viewBox="0 0 36 36"><rect width="36" height="36" rx="11" fill="url(#wing)"/><path d="M5 13 30 7 20 30 16 19 26 10 14 17Z" fill="white"/></svg>ZyxMail</div>';
const ib=(act,k,title,arg='',cls='')=>`<button type="button" class="ib ${cls}" data-act="${act}" data-arg="${esc(arg)}" title="${esc(title)}" aria-label="${esc(title)}">${icon(k)}</button>`;
const btn=(act,k,title,cls='btn',arg='')=>`<button type="button" class="${cls}" data-act="${act}" data-arg="${esc(arg)}">${k?icon(k):''}${esc(title)}</button>`;
const nav=(act,k,name,arg='',active=false,count=0)=>`<button class="nav ${active?'active':''}" data-act="${act}" data-arg="${esc(arg)}">${icon(k)}<span class="clip grow">${esc(name)}</span>${count?`<span class="count">${count}</span>`:''}</button>`;
const avatar=(s='?')=>`<span class="ava av${(s.charCodeAt(0)||0)%5}">${esc(Array.from(s.trim())[0]?.toUpperCase()||'?')}</span>`;
const size=n=>n>=1073741824?(n/1073741824).toFixed(2)+' GB':n>=1048576?(n/1048576).toFixed(1)+' MB':n>=1024?Math.ceil(n/1024)+' KB':n+' B';
const stamp=t=>new Date(t*1000).toLocaleString('zh-CN',{hour12:false});
const short=t=>{let d=new Date(t*1000);return d.toDateString()===new Date().toDateString()?d.toTimeString().slice(0,5):d.getMonth()+1+'月'+d.getDate()+'日'};
const empty=(title,text)=>`<div class="empty"><svg viewBox="0 0 360 250"><use href="#flight"/></svg><h3>${esc(title)}</h3><p>${esc(text)}</p></div>`;
const meter=u=>`<progress value="${u.used}" max="${u.quota_mb*1048576}"></progress><small>${size(u.used)} / ${size(u.quota_mb*1048576)}</small>`;
const search=(id,placeholder)=>`<label class="search">${icon('search')}<input type="search" id="${id}" placeholder="${placeholder}"></label>`;
const input=(label,name,val='',type='text',extra='')=>`<label>${label}<span class="field"><input name="${name}" type="${type}" value="${esc(val)}" ${extra}></span></label>`;
const folders={INBOX:['收件箱','inbox'],Starred:['星标邮件','star'],Sent:['已发送','send'],Drafts:['草稿箱','draft'],Archive:['归档','archive'],Junk:['垃圾邮件','junk'],Trash:['已删除','trash']};
let me,info,box='INBOX',list,current,chosen=new Set(),unread=false,offset=0,query='',page='users',stats;
let timer,notice,loading=0,reading=0;
function toast(msg,bad=false){
 let t=$('#toast'); if(dialog.open)dialog.append(t);else document.body.append(t);
 t.textContent=msg;t.className=bad?'bad':'';t.hidden=false;clearTimeout(notice);notice=setTimeout(()=>t.hidden=true,3400);
}
dialog.addEventListener('close',()=>{if($('#toast',dialog))document.body.append($('#toast'));});
async function api(act,params={}){
 const r=await fetch('/api/'+act,{method:'POST',headers:{'Content-Type':'application/json','X-Zyx':'1'},body:JSON.stringify(params)});
 const v=await r.json().catch(()=>({error:r.status===413?'邮件过大':'请求失败：'+r.status}));
 if(r.status===401&&act!=='login'){login();throw Error('请登录')}
 if(!r.ok)throw Error(v.error||'服务暂不可用');return v;
}
function login(){
 me=null;clearInterval(timer);if(dialog.open)dialog.close();
 document.title='ZyxMail · '+(admin?'管理后台':'登录邮箱');
 root.innerHTML=`<section class="login"><div class="poster"><svg class="scene" viewBox="0 0 640 840" preserveAspectRatio="xMidYMid slice"><use href="#scene"/></svg>${brand}<div class="tagline"><strong>每一封信，都有归处。</strong><p>ZYXMAIL &nbsp; / &nbsp; YOUR PRIVATE MAILBOX</p></div></div>
 <div class="sign"><form id="login">${brand}<h1>${admin?'管理后台':'欢迎回来'}</h1><p class="muted">${admin?'使用管理员邮箱登录 ZyxMail':'登录你的 ZyxMail 邮箱'}</p><div class="stack">
 <label>邮箱地址<span class="field">${icon('mail')}<input type="email" name="email" placeholder="name@example.com" autocomplete="username" required autofocus></span></label>
 <label>密码<span class="field">${icon('lock')}<input type="password" name="password" autocomplete="current-password" placeholder="输入密码" required>${ib('eye','eye','显示或隐藏密码')}</span></label></div>
 <button class="primary">${admin?'登录后台':'登 录'}${icon('chev')}</button><div class="switch"><a href="${admin?'/':'/admin'}">${admin?'返回邮箱登录':'管理员入口'}</a></div></form></div></section>`;
}
async function boot(){
 clearInterval(timer);info=await api('me');me=info.user;
 document.title=admin?'管理后台 · ZyxMail':'我的邮箱 · ZyxMail';
 if(admin&&!me.admin){root.innerHTML=empty('仅限管理员','当前账户没有管理权限')+' ';$('.empty').insertAdjacentHTML('beforeend','<a href="/">进入邮箱</a>'+btn('logout','','切换账户'));return}
 root.innerHTML=`<section class="shell"><aside></aside><div class="overlay" data-act="menu"></div>${admin?'<section class="admin"></section>':
 `<section class="mail"><div class="column"><div class="listhead"><div class="row">${ib('menu','menu','打开菜单','','mobile')}<h2 class="grow clip" id="title"></h2>${ib('refresh','refresh','刷新')}</div>
 ${search('search','搜索发件人、主题、摘要')}<div class="tabs"></div></div><div class="feeds"></div><div class="pages"></div>${btn('compose','write','','primary mobile fab')}</div><article class="reader"></article></section>`}</section>`;
 if(admin){await dashboard();return}
 box='INBOX';current=null;unread=false;query='';offset=0;chosen.clear();
 $('#search').oninput=e=>{query=e.target.value;offset=0;chosen.clear();clearTimeout(timerSearch);timerSearch=setTimeout(()=>refresh().catch(error),230)};
 placeholder();await refresh();
 timer=setInterval(()=>{if(!document.hidden&&!dialog.open&&!chosen.size)refresh().catch(error)},30000);
}
let timerSearch;
function sidebar(){
 const mg=[['users','users','用户管理'],['jobs','send','投递队列'],['server','server','服务配置']];
 let html=brand+(admin?btn('new','plus','添加用户','primary'):btn('compose','write','写邮件','primary'))+'<div class="navs">';
 if(admin)html+=mg.map(([id,k,t])=>nav('page',k,t,id,page===id,id==='jobs'?stats.jobs.length:0)).join('');
 else{
  html+=Object.keys(folders).map(id=>nav('open',folders[id][1],folders[id][0],id,box===id,id==='Starred'?list.star:((list.counts[id]||[])[id==='Drafts'?0:1]))).join('');
  html+='<div class="between navtitle">我的文件夹'+ib('folder','plus','新建文件夹')+'</div>';
  html+=me.folders.filter(id=>!Object.hasOwnProperty.call(folders,id)).map(id=>nav('open','folder',id,id,box===id,list.counts[id]?.[1])).join('');
 }
 html+='</div>';
 if(!admin)html+='<div class="usage"><small>邮箱容量</small>'+meter(me)+'</div>';
 if(me.admin)html+=`<a class="nav" href="${admin?'/':'/admin'}">${icon(admin?'mail':'board')}${admin?'返回邮箱':'管理后台'}</a>`;
 html+=`<button class="profile" data-act="profile">${avatar(me.name||me.email)}<span class="grow"><b class="clip">${esc(me.name||me.email.split('@')[0])}</b><small class="clip">${esc(me.email)}</small></span>${icon('chev')}</button>`;
 $('aside').innerHTML=html;
}
async function refresh(){
 if(!me||admin)return;
 const n=++loading;
 const data=await api('list',{folder:box,star:box==='Starred',q:query,offset,unread});
 if(n!==loading||!me)return;
 list=data;me=list.user;
 if(!list.items.length&&offset){offset=Math.max(0,offset-50);return refresh()}
 sidebar();renderList()
}
function renderList(){
 $('#title').textContent=Object.hasOwnProperty.call(folders,box)?folders[box][0]:box;
 const bulk=chosen.size>0;
 $('.tabs').innerHTML=(bulk?`<small>已选 ${chosen.size}</small>${ib('seen','read','标记已读')}${ib('unread','mail','标记未读')}${ib('move','move','移动')}${ib('trash','trash',box==='Trash'?'永久删除':'删除','','red')}`:
 `<button class="${!unread?'active':''}" data-act="all">全部 ${!unread?list.total:''}</button><button class="${unread?'active':''}" data-act="filter">未读 ${unread?list.total:''}</button>${!Object.hasOwnProperty.call(folders,box)?ib('folder','write','编辑文件夹',box):''}`)+`<input title="全选当前页" aria-label="全选当前页" type="checkbox" id="all" ${list.items.length&&chosen.size===list.items.length?'checked':''}>`;
 $('.feeds').classList.toggle('bulk',bulk);
 $('.feeds').innerHTML=list.items.map(m=>{
  const title=['Sent','Drafts'].includes(m.folder)?m.to||'未填写收件人':m.name||m.from||'未知发件人';
  return `<div tabindex="0" role="button" data-act="read" data-arg="${m.uid}" class="letter ${!(m.flags&1)?'unread':''} ${m.uid===current?.meta.uid||chosen.has(m.uid)?'selected':''}">
  ${avatar(title)}<label class="pick"><input type="checkbox" aria-label="选择邮件" data-id="${m.uid}" ${chosen.has(m.uid)?'checked':''}></label>
  <div class="grow"><div class="row"><span class="clip grow sender">${esc(title)}</span><time>${short(m.at)}</time></div>
  <div class="row"><div class="clip grow subject">${esc(m.subject||'（无主题）')}</div>${m.attachments?icon('clip'):''}</div>
  <div class="row"><span class="clip grow preview">${esc(m.preview||'无正文')}</span>${starBtn(m)}</div></div></div>`
 }).join('')||empty(query?'没有匹配的邮件':unread?'没有未读邮件':'这里还没有邮件',query?'尝试其他关键词':'新邮件会显示在这里');
 $('.pages').hidden=list.total<=50;
 $('.pages').innerHTML=`<div class="between"><small>${offset+1}–${offset+list.items.length} / ${list.total}</small><div>${offset?ib('prev','back','上一页'):''}${offset+50<list.total?ib('next','chev','下一页'):''}</div></div>`
}
const starBtn=m=>ib(m.flags&2?'unstar':'star','star',m.flags&2?'取消星标':'添加星标',m.uid,m.flags&2?'star':'');
function placeholder(){
 current=null;reading++;$('.mail').classList.remove('reading');
 $('.reader').innerHTML=empty('选择一封邮件','在左侧列表中选择邮件，即可在这里阅读');
}
async function read(uid){
 const n=++reading;
 const data=await api('read',{uid});if(n!==reading)return;
 chosen.clear();current=data;
 if(data.meta.folder==='Drafts'){compose('draft');placeholder();return refresh()}
 $('.mail').classList.add('reading');reader();await refresh();
}
function authSummary(a){
 if(!a)return '';
 const labels={pass:'通过',fail:'未通过',softfail:'软失败',neutral:'中性',temperror:'临时错误',permerror:'永久错误',none:'无结果'};
 const label=s=>esc(labels[s]||'未判定');
 const dkim=a.dkim.length?a.dkim.map(label).join(' / '):'未判定';
 return `<div class="auth-summary" title="收信时的域名认证结果，不代表邮件内容安全"><span>SPF · ${label(a.spf)}</span><span>DKIM · ${dkim}</span><span class="${a.dmarc==='fail'?'red':''}">DMARC · ${label(a.dmarc)}</span></div>`
}
function reader(){
 const {meta:m,body,files}=current;
 $('.reader').innerHTML=`<div class="tools">${ib('back','back','返回','','mobile back')}${ib('reply','reply','回复')}${ib('forward','forward','转发')}<span class="vline"></span>${ib('archive','archive','归档')}${ib('move','move','移动')}${ib('unread','mail','标记未读')}${ib('trash','trash',m.folder==='Trash'?'永久删除':'删除','','red')}<span class="grow"></span>${starBtn(m)}<a class="ib row" title="下载原文" href="/file/${m.uid}/raw">${icon('download')}</a></div>
 <div class="content"><h1>${esc(m.subject||'（无主题）')}</h1><div class="row senderinfo">${avatar(m.name||m.from)}<div class="grow"><b>${esc(m.name||m.from||'未知发件人')}</b> ${esc(m.name?m.from:'')}<div>收件人：${esc(m.to||'未显示')}</div>${m.cc?'抄送：'+esc(m.cc):''}</div><small>${stamp(m.at)}</small></div>
 ${authSummary(m.auth)}
 <div class="body">${esc(body||'（无正文）')}</div>
 <div class="files">${files.map(f=>`<a class="file" href="/file/${m.uid}/${f.index}">${icon('clip')}<span class="clip">${esc(f.name)}</span><small>${size(f.size)}</small>${icon('download')}</a>`).join('')}</div>
 <div class="row">${btn('reply','reply','回复')}${btn('forward','forward','转发')}</div></div>`
}
async function change(op,ids,folder){
 await api('change',{op,ids,folder});
 if(current&&ids.includes(current.meta.uid)){
  if(op==='star'||op==='unstar'){current.meta.flags=op==='star'?current.meta.flags|2:current.meta.flags&~2;reader()}
  else if(op!=='seen')placeholder()
 }
 chosen.clear();await refresh()
}
let onSubmit,files=[],draft,replyId,dirty=false;
function modal(title,body,foot='',submit=null,kind=''){
 if($('#toast',dialog))document.body.append($('#toast'));
 dialog.className=kind;onSubmit=submit;dirty=false;
 dialog.innerHTML=`<form><div class="cardhead"><h3>${esc(title)}</h3>${ib('close','x','关闭')}</div><div class="formbody ${kind?'':'stack'}">${body}</div>${foot?'<div class="formfoot">'+foot+'</div>':''}</form>`;
 if(!dialog.open)dialog.showModal();
}
const submitBtn=(t='保存',k='check')=>'<span class="grow"></span>'+btn('close','','取消')+`<button class="primary">${icon(k)}${t}</button>`;
function close(){
 if(dirty&&!confirm('放弃未保存的邮件内容？'))return;
 dirty=false;dialog.close()
}
dialog.oncancel=e=>{e.preventDefault();close()};
dialog.oninput=()=>{if(dialog.classList.contains('compose'))dirty=true};
function account(){
 modal(me.name||'个人设置',`<div class="row">${avatar(me.email)}<div class="grow"><b>${esc(me.email)}</b>${meter(me)}</div></div>
 ${nav('settings','server','客户端设置')}${nav('password','lock','修改密码')}${nav('logout','logout','退出登录')}`)
}
function ports(){
 return `<div><small>邮件服务器</small><h3>${esc(info.hostname)}</h3></div><div class="ports">${Object.keys(info.ports).map(k=>`<div class="between"><small>${k}</small><b>${info.ports[k]||'—'}</b></div>`).join('')}</div><div class="muted small">登录名为完整邮箱地址。带 S 后缀的协议使用隐式 TLS；${info.tls?'其余邮件端口可升级到 TLS。':'当前未配置 TLS，仅限本机。'}<br>单封邮件上限 ${info.max} MB（含附件编码）。</div>`
}
function showFiles(){
 $('#uploads').innerHTML=files.map((f,i)=>`<span class="file">${icon('clip')}<span class="clip">${esc(f.name)}</span><small>${size(f.size)}</small>${ib('removeFile','x','移除此附件',i)}</span>`).join('')
}
function compose(mode){
 const c=current||{},m=c.meta||{},isDraft=mode==='draft',reply=mode==='reply',fwd=mode==='forward';
 draft=isDraft?m.uid:null;replyId=reply?c.mid||'':'';
 files=isDraft?c.files.slice():[];
 const body=isDraft?c.body:(reply||fwd)?'\n\n'+(fwd?'---------- 转发邮件 ----------\n':'')+stamp(m.at)+' '+m.from+' 写道：\n'+c.body.split('\n').map(s=>'> '+s).join('\n'):'';
 const to=isDraft?m.to:reply?(c.reply||m.from):'';
 const subject=isDraft?m.subject:reply?'Re: '+m.subject:fwd?'Fwd: '+m.subject:'';
 modal(isDraft?'编辑草稿':reply?'回复邮件':fwd?'转发正文':'写邮件',`<div class="row">收件人<input name="to" placeholder="多个地址用逗号分隔" value="${esc(to)}" autofocus><button type="button" class="link" data-act="cc">抄送 / 密送</button></div>
 <div class="row extra" ${isDraft&&(m.cc||c.bcc)?'':'hidden'}>抄送<input name="cc" value="${isDraft?esc(m.cc):''}"></div>
 <div class="row extra" ${isDraft&&(m.cc||c.bcc)?'':'hidden'}>密送<input name="bcc" value="${isDraft?esc(c.bcc):''}"></div>
 <div class="row">主题<input name="subject" maxlength="500" placeholder="邮件主题" value="${esc(subject)}"></div>
 <textarea name="body" placeholder="写下你的邮件…">${esc(body)}</textarea><div class="files" id="uploads"></div><input type="file" id="upload" multiple hidden>`,
 `<button class="primary">${icon('send')}发送</button>${btn('attach','clip','附件')}<span class="grow"></span>${btn('save','draft','存草稿')}`,
 data=>send(data,false),'compose');
 showFiles()
}
const readFile=f=>new Promise((resolve,reject)=>{
 const reader=new FileReader();reader.onload=()=>resolve({name:f.name,data:reader.result.split(',')[1]});reader.onerror=()=>reject(Error('无法读取附件'));reader.readAsDataURL(f)
});
async function send(data,save){
 if(files.reduce((n,f)=>n+f.size,0)>info.max*1048576)throw Error('附件过大');
 data.draft=draft;data.reply=replyId;data.files=await Promise.all(files.filter(f=>f instanceof File).map(readFile));data.keep=files.filter(f=>!(f instanceof File)).map(f=>f.index);
 const r=await api(save?'draft':'send',data);
 dirty=false;dialog.close();toast(save?'草稿已保存':r.queued?'已提交，外部邮件排队投递中':'邮件已送达');files=[];await refresh();
}

// Version checks and installs run on the server, never in the browser.
function updateCard(s){
 const busy=s.phase==='checking'||s.phase==='installing';
 const enabled=s.mode!=='off'&&s.phase!=='unavailable';
 const modes={off:'已关闭',check:'仅检查',manual:'确认后安装',auto:'自动安装'};
 const phases={idle:'等待首次检查',unavailable:'此构建未指定发布仓库或平台不受支持',checking:'正在检查稳定版…',current:'无需更新',available:'发现新版本',installing:'正在校验并安装，服务将重启…',check_failed:'检查失败，请稍后重试',install_failed:'更新失败，保留原版本，请检查安装权限和发布包'};
 const note=s.mode==='off'?'如需启用，请在服务配置中设置 update_mode 并重启。':phases[s.phase];
 const action=s.mode==='auto'?'检查并更新':'检查更新';
 return '<div class="row update-title"><strong>软件更新</strong><span class="muted">'+modes[s.mode]+'</span></div>'+
  '<div>当前版本 v'+esc(s.current)+(s.latest?' · 最新稳定版 v'+esc(s.latest):'')+'</div>'+
  '<div role="status">'+note+'</div>'+
  (s.checked_at?'<small>上次检查：'+esc(new Date(s.checked_at*1000).toLocaleString())+'</small>':'')+
  (enabled&&!busy?'<div class="row update-actions">'+btn('check-update','refresh',action)+
   (s.mode==='manual'&&s.phase==='available'?btn('install-update','','安装并重启','primary'):'')+'</div>':'');
}
function showUpdate(box,s){
 if(!box?.isConnected)return;
 box.innerHTML=updateCard(s);
 box.dataset.version=s.latest||'';
 box.dataset.mode=s.mode;
 if(s.phase!=='checking'&&s.phase!=='installing')return;
 setTimeout(async()=>{
  if(!box.isConnected)return;
  try{showUpdate(box,await api('update-status'))}
  catch{if(box.isConnected)box.textContent='连接中断，服务可能正在重启，请稍后刷新。'}
 },2000)
}
async function requestUpdate(action){
 const box=document.querySelector('#software-update');
 const install=action==='install-update';
 if((install||box.dataset.mode==='auto')&&!confirm((install?'安装 v'+box.dataset.version:'若发现新版本将自动安装')+' 并重启服务，连接可能中断。是否继续？'))return;
 const s=await api(action,install?{version:box.dataset.version}:{});
 showUpdate(box,s)
}
async function dashboard(){
 stats=await api('admin');sidebar();
 const users=stats.users,total=users.reduce((s,u)=>s+u.used,0),messages=users.reduce((s,u)=>s+u.count,0);
 const heading={users:'用户管理',jobs:'投递队列',server:'服务配置'}[page];
 const tiles=[['users','邮箱账户',users.length],['mail','存储邮件',messages],['server','已用空间',size(total)],['send','待投递',stats.jobs.length]];
 let html=`<div class="between"><div class="row">${ib('menu','menu','打开菜单','','mobile')}<div><h1>${heading}</h1><p class="muted">${esc(info.hostname)} &nbsp;·&nbsp; ${esc(stats.route)}</p></div></div><div class="row">${ib('refresh','refresh','刷新')}${page==='users'?btn('new','plus','添加用户','primary mobile'):''}</div></div>
 <div class="stats">${tiles.map(([k,t,n],i)=>`<div class="stat"><div class="row muted"><span class="tile av${i}">${icon(k)}</span>${t}</div><strong>${n}</strong></div>`).join('')}</div>`;
 if(page==='users'){
  html+=`<section class="card"><div class="cardhead"><h3>邮箱用户</h3>${search('find','搜索姓名或地址')}</div><div class="scroll"><table><thead><tr><th>用户</th><th>角色</th><th>状态</th><th>容量使用</th><th>邮件</th><th>操作</th></tr></thead><tbody>
  ${users.map(u=>`<tr data-email="${esc(u.email)}"><td><div class="row">${avatar(u.name||u.email)}<div><b>${esc(u.name||u.email.split('@')[0])}</b><br><small>${esc(u.email)}</small></div></div></td><td>${u.admin?'管理员':'普通用户'}</td><td><span class="badge ${u.disabled?'off':''}">${u.disabled?'已停用':'正常'}</span></td><td>${meter(u)}</td><td>${u.count}</td><td>${btn('edit','','编辑','link',u.email)}</td></tr>`).join('')}
  </tbody></table></div></section>`
 }else if(page==='jobs'){
  html+='<section class="card">'+(stats.jobs.length?`<div class="scroll"><table><thead><tr><th>收件人 / 来源</th><th>重试</th><th>下次投递</th><th>操作</th></tr></thead><tbody>${stats.jobs.map(j=>`<tr><td>${esc(j.to)}<br><small>${esc(j.from)}</small></td><td>${j.tries}</td><td>${j.next?stamp(j.next):'已暂停'}<div class="error">${esc(j.error)}</div></td><td>${btn('retry','','重试','link',j.id)}　${btn('cancel','','取消','link',j.id)}</td></tr>`).join('')}</tbody></table></div>`:empty('队列为空','当前没有等待投递的外部邮件'))+'</section>'
 }else{
  const auth={off:'未启用',monitor:'仅记录',enforce:'按 DMARC 策略处理'}[stats.inbound_auth];
  html+=`<section class="card"><div class="stack">${ports()}
   <div>托管域名：${info.domains.map(esc).join('、')}</div>
   <div>入站 SPF / DKIM / DMARC：${auth||'未知'}</div>
   <div>外发 DKIM 签名域名：${stats.dkim.map(esc).join('、')||'未配置'}</div>
   <div>运行时间：${Math.floor(stats.uptime/3600)} 小时 ${Math.floor(stats.uptime/60)%60} 分钟</div>
   <small>服务参数由服务器配置文件管理，修改后重启生效。签名域名仅表示密钥已加载，不代表 DNS 已生效。</small></div></section>
   <section class="card"><div class="stack" id="software-update"></div></section>`
 }
 $('.admin').innerHTML=html;
 showUpdate(document.querySelector('#software-update'),stats.update);
 if($('#find'))$('#find').oninput=e=>$$('tbody tr').forEach(r=>r.hidden=!r.firstChild.textContent.toLowerCase().includes(e.target.value.trim().toLowerCase()))
}
function edit(email){
 const u=stats.users.find(v=>v.email===email)||{};
 modal(email?'编辑用户':'添加用户',
 input('邮箱地址','email',email,'email',email?'readonly':'required placeholder="name@'+esc(info.domains[0])+'"')+
 input('显示名称','name',u.name)+input(email?'重设密码（留空不修改）':'初始密码','password','','password',(email?'':'required ')+'minlength="10" autocomplete="new-password" placeholder="至少 10 个字符"')+
 input('邮箱配额（MB）','quota_mb',u.quota_mb||1024,'number','min="1" max="1000000" required')+
 input('邮箱别名','aliases',(u.aliases||[]).join(', '),'text','placeholder="多个地址以逗号分隔"')+
 `<div class="between"><label class="row"><input type="checkbox" name="admin" ${u.admin?'checked':''}>管理员</label><label class="row"><input type="checkbox" name="disabled" ${u.disabled?'checked':''}>停用账户</label></div>`,
 (u.disabled?btn('remove','','删除','danger',email):'')+submitBtn(),async data=>{
  data.quota_mb=Number(data.quota_mb);data.disabled=!!data.disabled;data.admin=!!data.admin;
  await api(email?'edit':'create',data);dialog.close();toast('用户信息已保存');await dashboard()
 })
}
function error(e){if(me||$('#login'))toast(e.message||'操作失败',true)}
async function busy(button,action){
 if(button?.disabled)return;
 if(button)button.disabled=true;
 try{await action()}catch(e){error(e)}finally{if(button)button.disabled=false}
}
document.addEventListener('submit',e=>{
 e.preventDefault();const form=e.target;
 const data=Object.fromEntries(new FormData(form));
 busy(e.submitter||$('button.primary',form),async()=>{
  if(form.id==='login'){await api('login',data);await boot()}
  else if(onSubmit)await onSubmit(data)
 })
});
document.addEventListener('change',e=>{
 const t=e.target;
 if(t.id==='upload'){files.push(...t.files);t.value='';dirty=true;showFiles();return}
 if(t.id==='all'){chosen=new Set(t.checked?list.items.map(m=>m.uid):[]);renderList()}
 if(t.dataset.id){const id=+t.dataset.id;if(t.checked)chosen.add(id);else chosen.delete(id);renderList()}
});
document.addEventListener('keydown',e=>{
 if(e.key==='Enter'&&e.target.classList.contains('letter'))e.target.click();
 if(e.key==='Escape'&&!dialog.open)$('.shell')?.classList.remove('open')
});
async function openFolder(id){
 $('.shell').classList.remove('open');box=id;offset=0;query='';unread=false;chosen.clear();$('#search').value='';placeholder();$('.feeds').scrollTop=0;await refresh()
}
document.addEventListener('click',e=>{
 if(e.target.closest('.pick'))return;
 const b=e.target.closest('[data-act]');if(!b)return;
 const act=b.dataset.act,arg=b.dataset.arg||'';
 const ids=chosen.size?Array.from(chosen):current?[current.meta.uid]:[];
 busy(b,async()=>{
 switch(act){
 case 'eye':{let i=$('#login input[name=password]');i.type=i.type==='password'?'text':'password';break}
 case 'logout':await api('logout');location.reload();break;
 case 'menu':$('.shell').classList.toggle('open');break;
 case 'profile':account();break;
 case 'settings':modal('客户端设置',ports());break;
 case 'password':modal('修改密码',input('原密码','current','','password','required autocomplete="current-password"')+input('新密码','password','','password','minlength="10" required autocomplete="new-password"'),submitBtn(),async p=>{await api('password',p);dialog.close();login();toast('已更新，请重新登录')});break;
 case 'open':await openFolder(arg);break;
 case 'check-update':case 'install-update':await requestUpdate(act);break;
 case 'refresh':await (admin?dashboard():refresh());toast('已刷新');break;
 case 'read':await read(+arg);break;
 case 'back':placeholder();renderList();break;
 case 'filter':case 'all':unread=act==='filter';offset=0;await refresh();break;
 case 'prev':case 'next':offset+=act==='next'?50:-50;chosen.clear();$('.feeds').scrollTop=0;await refresh();break;
 case 'star':case 'unstar':await change(act,[+arg]);break;
 case 'seen':case 'unread':await change(act,ids);break;
 case 'archive':await change('move',ids,'Archive');break;
 case 'trash':
  if(box==='Trash'||(!chosen.size&&current?.meta.folder==='Trash')){
   if(confirm('永久删除所选邮件？此操作不可撤销。'))await change('delete',ids)
  }else await change('move',ids,'Trash');break;
 case 'move':modal('移动邮件',`<label>目标文件夹<span class="field"><select name="folder">${me.folders.filter(f=>f!==box).map(f=>`<option value="${esc(f)}">${esc(Object.hasOwnProperty.call(folders,f)?folders[f][0]:f)}</option>`).join('')}</select></span></label>`,submitBtn('移动'),async p=>{await change('move',ids,p.folder);dialog.close()});break;
 case 'folder':modal(arg?'编辑文件夹':'新建文件夹',input('文件夹名称','new',arg,'text','required maxlength="60"'),(arg?btn('dropFolder','','删除','danger',arg):'')+submitBtn(),async p=>{await api('folder',{old:arg,new:p.new});dialog.close();await openFolder(p.new)});break;
 case 'dropFolder':if(confirm('删除此空文件夹？')){await api('folder',{old:arg});dialog.close();await openFolder('INBOX')}break;
 case 'compose':case 'reply':case 'forward':$('.shell').classList.remove('open');compose(act);break;
 case 'attach':$('#upload').click();break;
 case 'removeFile':files.splice(+arg,1);dirty=true;showFiles();break;
 case 'cc':$$('.extra').forEach(el=>el.hidden=!el.hidden);break;
 case 'save':await send(Object.fromEntries(new FormData($('form',dialog))),true);break;
 case 'close':close();break;
 case 'new':case 'edit':edit(arg);break;
 case 'page':page=arg;$('.shell').classList.remove('open');await dashboard();break;
 case 'remove':if(confirm('永久删除 '+arg+' 和该用户的全部邮件？')){await api('remove',{email:arg});dialog.close();await dashboard()}break;
 case 'retry':case 'cancel':if(act==='retry'||confirm('取消本次投递？')){await api(act,{id:arg});await dashboard()}break;
 }
 })
});
boot().catch(e=>{if(!$('#login')){login();error(e)}});
