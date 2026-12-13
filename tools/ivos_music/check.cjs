/* Integration check with a disposable browser profile and no external URLs. */
const {chromium}=require('playwright-core');
const {pathToFileURL}=require('node:url');
const {join}=require('node:path');
const {execFileSync}=require('node:child_process');
const assert=require('node:assert/strict');
(async()=>{
 const browser=await chromium.launch({channel:'chrome',headless:true,args:['--disable-background-networking']});
 try {
  const page=await browser.newPage({viewport:{width:1360,height:800},offline:true});
  const errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  page.on('console',e=>{if(e.type()==='error') errors.push(e.text());});
  page.on('request',r=>{if(/^https?:/.test(r.url())) errors.push(r.url());});
  await page.goto(pathToFileURL(join(__dirname,'index.html')).href);
  await page.evaluate(()=>document.fonts.ready);
  if(process.env.SONA_PREVIEW) await page.screenshot({path:process.env.SONA_PREVIEW});
  await page.click('#play');
  const playing=()=>page.waitForFunction(()=>!audio.paused && audio.currentTime>.1 && audio.webkitAudioDecodedByteCount>0,null,{timeout:5000});
  await playing();
  await page.click('#play');assert(await page.evaluate(()=>audio.paused));
  await page.click('#favorite'); await page.click('[data-view=liked]');
  assert.equal(await page.locator('.pick').count(),1);
  const make=(name,codec,fmt)=>({name,mimeType:'audio/'+fmt,buffer:execFileSync('ffmpeg',['-loglevel','error','-f','lavfi','-i','sine=frequency=400:duration=6','-c:a',codec,'-f',fmt,'-'])});
  const test=make('Awa - Rêve.mp3','libmp3lame','mp3');
  await page.check('#keep');
  await page.setInputFiles('#files',[test,make('Fête.wav','pcm_s16le','wav')]);
  await playing();
  console.log('MP3',await page.evaluate(()=>[audio.currentTime,audio.webkitAudioDecodedByteCount]));
  await page.fill('#search','reve');
  assert.equal(await page.locator('.pick').count(),1);
  await page.fill('#search','');
  await page.click('#next');await playing();
  assert.equal(await page.locator('#song').textContent(),'Fête');
  console.log('WAV',await page.evaluate(()=>[audio.currentTime,audio.webkitAudioDecodedByteCount]));
  await page.click('#seek',{position:{x:120,y:10}});
  assert(await page.evaluate(()=>audio.currentTime>1));
  await page.click('#mute');assert(await page.evaluate(()=>audio.muted));
  await page.reload();await page.click('[data-view=local]');
  await page.waitForFunction(()=>document.querySelectorAll('.pick').length===2);
  await page.locator('.row button+button').first().click();
  await page.waitForFunction(()=>document.querySelectorAll('.pick').length===1);
  await page.uncheck('#keep');
  await page.evaluate(bytes=>{
    const dt=new DataTransfer();
    dt.items.add(new File([Uint8Array.from(bytes)],'Déposé.mp3',{type:'audio/mpeg'}));
    document.dispatchEvent(new DragEvent('drop',{dataTransfer:dt}));
  },[...test.buffer]);
  await playing();assert.equal(await page.locator('#song').textContent(),'Déposé');
  for(const width of [390,768,1024,1440]) {
    await page.setViewportSize({width,height:800});
    assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'overflow '+width);
  }
  assert.deepEqual(errors,[]);
  console.log('Sona OK');
 } finally {await browser.close();}
})().catch(err=>{console.error(err);process.exitCode=1;});
