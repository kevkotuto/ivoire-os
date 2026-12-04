// Each preview plays the same one-shot APNG offered for download.
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
function play(img, slug) {
 if (reduced.matches) return;
 const take = img.dataset.take === '1' ? '2' : '1';
 img.dataset.take = take;
 img.src = 'apng/'+slug+'.apng?lecture='+take;
}
reduced.addEventListener('change', () => {
 if (reduced.matches) {
   for (const img of document.querySelectorAll('img[data-take]')) {
     img.src = img.dataset.still;
     delete img.dataset.take;
   }
 }
});
for(const link of document.querySelectorAll('.grid a[download]')){
 const img=link.querySelector('img'), label=link.textContent.trim();
 const slug=link.getAttribute('href').split('/').pop().replace('.png','');
 const b=document.createElement('button');
 b.className='icon-preview';b.type='button';b.setAttribute('aria-label','Animer '+label);
 img.dataset.still=img.getAttribute('src');
 b.append(img,link.querySelector('span'));
 const tile=document.createElement('div');tile.className='icon-card';tile.id=slug;
 link.replaceWith(tile);link.textContent='PNG';link.setAttribute('aria-label','Télécharger '+label+' en PNG');
 const animatedLink=document.createElement('a');
 animatedLink.href='apng/'+slug+'.apng';animatedLink.download=slug+'.apng';
 animatedLink.textContent='Animé';animatedLink.setAttribute('aria-label','Télécharger l’animation '+label);
 const formats=document.createElement('div');formats.className='formats';formats.append(link,animatedLink);
 tile.append(b,formats);
 b.addEventListener('pointerenter',e=>{if(e.pointerType!=='touch')play(img,slug)});
 b.addEventListener('focus',()=>{if(b.matches(':focus-visible'))play(img,slug)});
 b.addEventListener('click',()=>{
   document.querySelector('.icon-preview[aria-pressed=true]')?.setAttribute('aria-pressed','false');
   b.setAttribute('aria-pressed','true');play(img,slug);
 });
 b.setAttribute('aria-pressed','false');
}

function showLinkedIcon(){
 const card=document.getElementById(location.hash.slice(1));
 if (!card?.classList.contains('icon-card')) return;
 card.scrollIntoView({block:'center'});
}
showLinkedIcon();
window.addEventListener('hashchange',showLinkedIcon);
