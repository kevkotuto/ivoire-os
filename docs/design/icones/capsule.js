(() => {
 const host=document.querySelector('.iv-tray');
 if(!host)return;
 const wifi='<svg class="wifi-icon" viewBox="0 0 20 20" aria-hidden="true"><path d="M2 7q8-7 16 0M5 10q5-4.5 10 0M8 13q2-1.8 4 0"/><circle cx="10" cy="15.7" r=".85" fill="currentColor" stroke="none"/></svg>';
 const battery='<svg class="battery-icon" viewBox="0 0 24 16" aria-hidden="true"><rect x="1" y="2" width="18.5" height="12" rx="3"/><path d="M22 6v4"/><rect class="charge" x="3.5" y="4.5" width="0" height="7" rx="1" fill="currentColor" stroke="none"/><path class="unknown" d="M8 8h4"/></svg>';
 host.innerHTML='<button class="iv-trigger" aria-label="Ouvrir les contrôles système" aria-expanded="false">'+wifi+battery+'<span class="iv-percent" hidden></span><time></time></button><i class="iv-neck" aria-hidden="true"><svg viewBox="0 0 42 39"><path d="M0 7C15 15 27 19 42 3V36C27 20 15 24 0 32Z"/></svg></i><button class="iv-task" aria-label="Ouvrir le gestionnaire des tâches" title="Gestionnaire des tâches"><img src="activite.svg" alt=""></button><section class="iv-panel" hidden></section>';
 const get=s=>host.querySelector(s),trigger=get('.iv-trigger'),task=get('.iv-task'),panel=get('.iv-panel');
 let leaveTimer,raf,bat,mode;
 function reveal(){clearTimeout(leaveTimer);host.classList.add('unfolded')}
 function retract(){clearTimeout(leaveTimer);leaveTimer=setTimeout(()=>{if(panel.hidden&&!host.matches(':hover,:focus-within'))host.classList.remove('unfolded')},180)}
 host.addEventListener('pointerenter',reveal);host.addEventListener('pointerleave',retract);
 host.addEventListener('focusin',reveal);host.addEventListener('focusout',retract);
 const conn=navigator.connection;
 function status(){
   const radio=conn?.type;
   const net=!navigator.onLine?'Hors ligne':radio==='wifi'?'Connecté':radio && radio!=='unknown'?'Inactif':'Non détecté';
   const level=bat ? Math.round(bat.level*100)+' %'+(bat.charging?' · en charge':'') : 'Non détectée';
   get('.wifi-icon').classList.toggle('unavailable',net!=='Connecté');get('.battery-icon').classList.toggle('unavailable',!bat);
   const percent=get('.iv-percent');percent.hidden=!bat;percent.textContent=bat?Math.round(bat.level*100)+'%':'';
   get('.charge').setAttribute('width',bat?14*bat.level:0);get('.unknown').style.display=bat?'none':'';
   trigger.title='Wi-Fi · '+net+'     Batterie · '+level;
   if(mode==='controls'){get('.network-state').textContent=net;get('.battery-state').textContent=level}
 }
 navigator.getBattery?.().then(b=>{bat=b;status();b.addEventListener('levelchange',status);b.addEventListener('chargingchange',status)}).catch(()=>{});
 conn?.addEventListener('change',status);window.addEventListener('online',status);window.addEventListener('offline',status);
 function tick(){const n=new Date();get('time').dateTime=n.toISOString();get('time').textContent=n.toLocaleDateString('fr-FR',{weekday:'short',day:'numeric',month:'short'})+' '+n.toLocaleTimeString('fr-FR',{hour:'2-digit',minute:'2-digit'});setTimeout(tick,60000-Date.now()%60000)}
 function close(restore){cancelAnimationFrame(raf);mode=null;panel.hidden=true;trigger.setAttribute('aria-expanded','false');if(restore)trigger.focus();retract()}
 function open(view){
   cancelAnimationFrame(raf);reveal();mode=view;panel.hidden=false;trigger.setAttribute('aria-expanded','true');
   const controls=view==='controls';
   panel.innerHTML='<header><strong>'+(controls?'Contrôles système':'Gestionnaire des tâches')+'</strong><button aria-label="Fermer le panneau">×</button></header>'+(controls?'<dl><div><dt>Wi-Fi</dt><dd class="network-state"></dd></div><div><dt>Batterie</dt><dd class="battery-state"></dd></div></dl><button class="iv-open"><img src="activite.svg" alt="">Gestionnaire des tâches</button>':'<dl><div><dt>Rendu de cet aperçu</dt><dd class="iv-rate">Mesure…</dd></div></dl><svg class="iv-chart" viewBox="0 0 200 48" preserveAspectRatio="none" aria-label="Durée des images rendues"><path/></svg>');
   get('header button').onclick=()=>close(true);
   if(controls){get('.iv-open').onclick=()=>open('tasks');status();return}
   const points=[];let previous=0,stamp=0,count=0;
   function measure(t){
     if(previous){points.push(t-previous);if(points.length>64)points.shift();count++}
     if(!stamp)stamp=t;
     if(t-stamp>=250){get('.iv-rate').textContent=Math.round(count*1000/(t-stamp))+' i/s';get('.iv-chart path').setAttribute('d',points.map((n,i)=>(i?'L':'M')+(i*200/63).toFixed(1)+' '+(47-Math.min(45,n*.8)).toFixed(1)).join(' '));count=0;stamp=t}
     previous=t;raf=requestAnimationFrame(measure);
   }
   raf=requestAnimationFrame(measure);
 }
 trigger.onclick=()=>mode==='controls'?close(true):open('controls');task.onclick=()=>open('tasks');
 document.addEventListener('pointerdown',e=>{if(!host.contains(e.target)){if(!panel.hidden)close(false);host.classList.remove('unfolded')}});
 document.addEventListener('keydown',e=>{if(e.key==='Escape'&&!panel.hidden){close(true);e.stopImmediatePropagation()}},true);
 tick();status();
})();
