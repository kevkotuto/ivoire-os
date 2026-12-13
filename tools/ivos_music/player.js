'use strict';
const $ = id => document.getElementById(id);
const icons = {
  library:'M3 4v16M8 4v16M13 5l2 15M18 4l3 15',
  folder:'M3 19V5h7l2 3h9v11z',
  heart:'M12 21 3 12C-2 5 7 0 12 7 17 0 26 5 21 12Z',
  history:'M3 5v6h6M3 10a9 9 0 1 1 1 7M12 7v6l4 2',
  wave:'M3 10v4M8 5v14M13 2v20M18 7v10M22 10v4',
  plus:'M12 3v18M3 12h18',search:'M16 16l5 5M18 10a8 8 0 1 1-16 0 8 8 0 1 1 16 0',
  play:'M7 4v16l13-8Z',pause:'M6 4h4v16H6zM14 4h4v16h-4z',
  prev:'M5 5h1v14H5zM19 5v14L8 12Z',next:'M18 5h1v14h-1zM5 5v14l11-7Z',
  shuffle:'M3 6h2c6 0 7 12 13 12h3m-3-3 3 3-3 3M3 18h2q3 0 5-4m4-5q2-3 4-3h3m-3-3 3 3-3 3',
  repeat:'M3 12v-2q0-4 4-4h13l-3-3m3 3-3 3M21 12v2q0 4-4 4H4l3-3m-3 3 3 3',
  sound:'M3 9h4l5-4v14l-5-4H3zM16 8q4 4 0 8M19 5q7 7 0 14',
  mute:'M3 9h4l5-4v14l-5-4H3zM16 9l6 6m0-6-6 6',remove:'M6 6l12 12M6 18 18 6'
};
function icon(node, name) {
  const svg=document.createElementNS('http://www.w3.org/2000/svg','svg');
  svg.setAttribute('viewBox','0 0 24 24');
  svg.setAttribute('aria-hidden','true');
  const path=document.createElementNS(svg.namespaceURI,'path');
  for(const [attr,value] of Object.entries({d:icons[name],stroke:'currentColor',
      fill:['play','pause','prev','next'].includes(name)?'currentColor':'none',
      'stroke-width':1.7,'stroke-linecap':'round','stroke-linejoin':'round'})) path.setAttribute(attr,value);
  svg.append(path);
  node.replaceChildren(svg);
}
document.querySelectorAll('[data-icon]').forEach(node => {
  if(node.closest('button') && node.tagName === 'I') {
    const b=node.closest('button');
    b.setAttribute('aria-label',b.textContent.trim());
    b.title=b.textContent.trim();
  }
  icon(node,node.dataset.icon);
});
const audio=$('audio'), seek=$('seek'), volume=$('volume');
const demos=['Lagune','Après la pluie','Ébène','Soleil bas'].map((title,index) => ({
  id:'studio'+index, index,title,artist:'Studio ivOS',album:'Esquisses',ext:'WAV',
  duration:32*60/[92,84,106,77][index],hue:[0,164,301,47][index]
}));
const tracks=[...demos], favorites=new Set(), recent=[];
let current=null, view='all', queue=[...tracks], objectURL, shuffle=false;
const status = text => $('status').textContent=text;
const pressed = (el, active) => el.setAttribute('aria-pressed',String(active));
const fmt = s => Number.isFinite(s) ? Math.floor(s/60)+':'+String(Math.floor(s%60)).padStart(2,'0') : '–:––';
const fold = text => text.normalize('NFD').replace(/\p{M}/gu,'').toLowerCase();
const tint = track => track.cover?'none':'hue-rotate('+track.hue+'deg)';
function artwork(img,track) {
  img.src=track.cover || 'pochette.svg';
  img.style.filter=tint(track);
}
function visible() {
  const list = view==='recent' ? recent :
    tracks.filter(t => view==='all' || view==='liked' && favorites.has(t.id)
      || view==='local' && t.file || view==='studio' && !t.file);
  const words=fold($('search').value.trim()).split(/\s+/);
  return list.filter(t => {
    const haystack=fold([t.title,t.artist,t.album,t.file?.name,t.ext].join(' '));
    return words.every(word=>haystack.includes(word));
  });
}
function chooseSource(name) {
  view=name;
  for(const b of document.querySelectorAll('[data-view]')) {
    const active=b.dataset.view===view;
    pressed(b,active);
    if(active) $('viewName').textContent=b.textContent;
  }
  $('search').value='';
  render();
}
function render() {
  const list=visible();
  $('count').textContent=list.length+' titre'+(list.length>1?'s':'');
  const rows=document.createDocumentFragment();
  for(const t of list) {
    const row=document.createElement('div');
    row.className='row'+(t===current?' selected':'');
    const play=document.createElement('button');
    play.className='pick';
    play.setAttribute('aria-current',String(t===current));
    const img=new Image(); img.alt=''; img.loading='lazy'; artwork(img,t);
    const meta=document.createElement('div'),title=document.createElement('strong'),sub=document.createElement('span');
    title.textContent=t.title;
    sub.textContent=t.artist+(t.album?' · '+t.album:'');
    meta.append(title,sub);
    const time=document.createElement('time'); time.textContent=fmt(t.duration);
    play.append(img,meta,time);
    play.title=t.title+' · '+t.artist;
    play.onclick=()=>{queue=[...list]; if(current===t) toggle(); else load(t,true);};
    row.append(play);
    if(t.file) {
      const remove=document.createElement('button');
      remove.title='Retirer '+t.title+' de Sona';
      remove.setAttribute('aria-label',remove.title); icon(remove,'remove');
      remove.onclick=()=>forget(t);
      row.append(remove);
    }
    rows.append(row);
  }
  $('tracks').replaceChildren(rows);
  $('empty').hidden=!!list.length;
  $('empty').textContent=$('search').value ? 'Aucun titre trouvé.' :
    view==='liked'?'Touchez le cœur pour garder un titre ici.' :
    view==='recent'?'Les titres écoutés apparaîtront ici.' :
    'Déposez vos morceaux dans cette fenêtre ou choisissez « Ajouter des titres ».';
  if(current) {
    $('title').textContent=$('song').textContent=current.title;
    $('title').style.fontSize=current.title.length>12?'clamp(30px,4vw,76px)':'';
    $('artist').textContent=$('by').textContent=current.artist;
    $('format').textContent=current.file?current.ext:'Studio · '+current.ext;
    artwork($('cover'),current); artwork($('small'),current);
    pressed($('favorite'),favorites.has(current.id));
    $('favorite').ariaLabel=$('favorite').title=favorites.has(current.id)?'Retirer des favoris':'Ajouter aux favoris';
  }
}
async function play() {
  const requested=current;
  try { await audio.play(); }
  catch(err) {
    if(current===requested && err.name!=='AbortError')
      status(err.name==='NotAllowedError'?'Cliquez sur Lecture pour démarrer.':'Lecture impossible. Vérifiez le fichier ou son codec.');
  }
}
function timeline() {
  const duration=Number.isFinite(audio.duration)?audio.duration:current.duration;
  $('elapsed').textContent=fmt(audio.currentTime);
  $('length').textContent=fmt(duration);
  seek.disabled=!Number.isFinite(audio.duration) || !audio.duration;
  seek.value=duration?1000*audio.currentTime/duration:0;
  seek.style.setProperty('--value',seek.value/10+'%');
}
function load(t, start) {
  audio.pause();
  if(objectURL) URL.revokeObjectURL(objectURL);
  current=t;
  objectURL=URL.createObjectURL(t.file || studioClip(t.index));
  audio.src=objectURL;
  status(t.file? t.saved?'Copie conservée dans ce navigateur.':'Lecture locale · '+t.ext :
    'Extraits originaux du Studio ivOS. Glissez vos fichiers ici pour les écouter.');
  timeline(); render();
  if(start) play();
}
function toggle() { if(audio.paused) play(); else audio.pause(); }
function skip(step, auto=false) {
  if(!queue.length) queue=visible().length ? visible() : [...tracks];
  const index=queue.indexOf(current);
  if(auto && !shuffle && index===queue.length-1) return;
  if(shuffle && queue.length>1)
    load(queue[(index+1+Math.floor(Math.random()*(queue.length-1)))%queue.length],true);
  else load(queue[(Math.max(-1,index)+step+queue.length)%queue.length],true);
}
function syncPlay() {
  icon($('play'),audio.paused?'play':'pause');
  $('play').ariaLabel=audio.paused?'Lecture':'Pause';
  $('play').title=$('play').ariaLabel+' · Espace';
}
audio.onplay=()=>{
  syncPlay();
  if(recent.includes(current)) recent.splice(recent.indexOf(current),1);
  recent.unshift(current);
  if(view==='recent') render();
};
audio.onpause=syncPlay;
audio.onended=()=>skip(1,true);
audio.ontimeupdate=timeline;
audio.onloadedmetadata=()=>{current.duration=audio.duration;timeline();render();};
audio.onerror=()=>status('Le navigateur ne peut pas décoder ce fichier. Essayez un autre titre.');
seek.oninput=()=>{if(audio.duration) audio.currentTime=seek.value*audio.duration/1000;};
function syncSound() {
  volume.style.setProperty('--value',volume.value+'%');
  const muted=audio.muted || !audio.volume;
  icon($('mute'),muted?'mute':'sound'); pressed($('mute'),muted);
  $('mute').title=$('mute').ariaLabel=muted?'Rétablir le son':'Couper le son';
}
audio.onvolumechange=syncSound;
volume.oninput=()=>{audio.muted=false; audio.volume=volume.value/100; syncSound();};
volume.oninput();
$('mute').onclick=()=>{ if(!audio.volume) {volume.value=70; volume.oninput();} else audio.muted=!audio.muted; };
$('play').onclick=toggle;
$('prev').onclick=()=>{ if(audio.currentTime>3) audio.currentTime=0; else skip(-1); };
$('next').onclick=()=>skip(1);
$('repeat').onclick=()=>{audio.loop=!audio.loop;pressed($('repeat'),audio.loop);};
$('shuffle').onclick=()=>{shuffle=!shuffle;pressed($('shuffle'),shuffle);};
$('favorite').onclick=()=>{
  if(favorites.has(current.id)) favorites.delete(current.id); else favorites.add(current.id);
  render();
};
document.querySelectorAll('[data-view]').forEach(b=>b.onclick=()=>chooseSource(b.dataset.view));
$('search').oninput=render;
document.addEventListener('keydown',event=>{
  if(event.metaKey || event.ctrlKey || event.altKey || event.target.matches('input')) return;
  if(event.key==='/' ) { event.preventDefault(); $('search').focus(); }
  if(event.code==='Space' && !event.repeat && !event.target.closest('button')) {
    event.preventDefault();toggle();
  }
});

// IndexedDB is opt-in for user audio. Files never leave this browser profile.
const database=new Promise(resolve=>{
  try {
    const open=indexedDB.open('ivos-sona',1);
    open.onupgradeneeded=()=>open.result.createObjectStore('titles');
    open.onsuccess=()=>resolve(open.result);
    open.onerror=open.onblocked=()=>resolve(null);
  } catch { resolve(null); }
});
async function store(key,file) {
  const db=await database;
  if(!db) return false;
  try {
    const tx=db.transaction('titles','readwrite');
    const result=new Promise(resolve=>{
      tx.oncomplete=()=>resolve(true);
      tx.onerror=tx.onabort=()=>resolve(false);
    });
    if(file) tx.objectStore('titles').put(file,key); else tx.objectStore('titles').delete(key);
    return result;
  } catch {return false;}
}
async function forget(track) {
  if(track.saved && !await store(track.id,null)) {status('La copie locale n’a pas pu être supprimée.');return;}
  for(const list of [tracks,recent,queue]) {
    const i=list.indexOf(track); if(i>=0) list.splice(i,1);
  }
  favorites.delete(track.id);
  if(track.cover) URL.revokeObjectURL(track.cover);
  if(current===track) load(queue[0] || tracks[0],false);
  render();
  status('Titre retiré de Sona. Le fichier original reste intact.');
}

function addFiles(files, restored=false) {
  let first;
  const save=$('keep').checked && !restored;
  for(const file of files) {
    if(!file.type.startsWith('audio/') && !/\.(wav|wave|mp3|m4a|aac|mp4|flac|opus|ogg|webm|aiff?|mov)$/i.test(file.name)) continue;
    const id=JSON.stringify([file.webkitRelativePath||file.name,file.size,file.lastModified]);
    if(tracks.some(t=>t.id===id)) continue;
    const path=file.webkitRelativePath.split('/');
    const parts=file.name.replace(/\.[^.]+$/,'').split(/\s+[-–—]\s+/);
    const artist=parts.length>1?parts.shift():'Mes fichiers';
    const t={id,file,title:parts.join(' – '),artist,album:path.at(-2),ext:file.name.split('.').pop().toUpperCase(),
      hue:(tracks.length*71)%360,saved:restored};
    tracks.push(t);
    if(!first) first=t;
    if(save) store(id,file).then(ok=>{
      t.saved=ok;
      if(!ok) status('Stockage indisponible. Ces titres restent accessibles pendant la session.');
      else if(current===t) status('Copie conservée dans ce navigateur.');
    });
    if(t.ext==='MP3') readTags(t).catch(()=>{});
  }
  if(restored) {render();return;}
  if(!first) {status('Aucun nouveau fichier audio reconnu.');return;}
  chooseSource('local');
  queue=visible();
  load(first,true);
}

$('import').onclick=()=>$('files').click();
$('folder').onclick=()=>$('directory').click();
for(const picker of [$('files'),$('directory')]) picker.onchange=()=>{
  addFiles(picker.files); picker.value='';
};
document.addEventListener('dragover',e=>{e.preventDefault(); $('drop').hidden=false;});
document.addEventListener('dragleave',e=>{if(!e.relatedTarget) $('drop').hidden=true;});
document.addEventListener('drop',e=>{e.preventDefault();$('drop').hidden=true; addFiles(e.dataTransfer.files);});
database.then(db=>{
  if(!db){$('keep').disabled=true;return;}
  const read=db.transaction('titles').objectStore('titles').getAll();
  read.onsuccess=()=>addFiles(read.result,true);
});

// Only bounded, uncompressed ID3v2.3/2.4 frames. No external artwork URLs.
async function readTags(track) {
  const head=new Uint8Array(await track.file.slice(0,10).arrayBuffer());
  const str=b=>String.fromCharCode(...b);
  const size=(a,sync)=>a.reduce((n,v)=>n*(sync?128:256)+v,0);
  if(str(head.slice(0,3))!=='ID3' || ![3,4].includes(head[3]) || (head[5]&192)) return;
  const data=new Uint8Array(await track.file.slice(10,10+Math.min(4194304,size(head.slice(6),true))).arrayBuffer());
  for(let i=0;i+10<=data.length && data[i];) {
    const name=str(data.subarray(i,i+4)),len=size(data.subarray(i+4,i+8),head[3]===4);
    if(!len || i+10+len>data.length) break;
    const chunk=data.subarray(i+10,i+10+len);
    i+=10+len;
    if(data[i-len-1]!==0) continue;
    const key={TIT2:'title',TPE1:'artist',TALB:'album'}[name];
    if(key && len<=4096) {
      const decoder=new TextDecoder(['windows-1252','utf-16','utf-16be','utf-8'][chunk[0]]||'utf-8');
      const value=decoder.decode(chunk.subarray(1)).split('\0')[0].trim();
      if(value) track[key]=value;
    }
    if(name==='APIC' && !track.cover && tracks.includes(track)) {
      const end=chunk.indexOf(0,1);
      if(end<2 || end>40) continue;
      const mime=str(chunk.subarray(1,end)).toLowerCase();
      if(!['image/jpeg','image/png','image/webp'].includes(mime)) continue;
      const width=[1,2].includes(chunk[0])?2:1;
      let p=end+2;
      while(p<chunk.length && (chunk[p] || width===2 && chunk[p+1])) p+=width;
      if(p+width<chunk.length) track.cover=URL.createObjectURL(new Blob([chunk.subarray(p+width)],{type:mime}));
    }
  }
  render();
}
load(demos[0],false);
