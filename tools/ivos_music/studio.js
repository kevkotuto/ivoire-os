// Four short original instrumental sketches. Generate a mono PCM WAV on demand
// so the demos exercise exactly the same browser audio path as imported music.
function studioClip(index) {
  const rate = 24000, bpm = [92, 84, 106, 77][index], beat = 60 / bpm;
  const count = Math.round(32 * beat * rate);
  const buffer = new ArrayBuffer(44 + count * 2);
  const view = new DataView(buffer);
  const str = (off, value) => [...value].forEach((c, i) => view.setUint8(off + i, c.charCodeAt(0)));
  const u32 = (off, value) => view.setUint32(off, value, true);
  const u16 = (off, value) => view.setUint16(off, value, true);
  str(0,'RIFF'); u32(4,36+count*2); str(8,'WAVEfmt '); u32(16,16);
  u16(20,1); u16(22,1); u32(24,rate); u32(28,rate*2); u16(32,2); u16(34,16);
  str(36,'data'); u32(40,count*2);
  const chords = [[45,52,55,60,64],[41,48,52,57,60],[48,55,59,62,64],[43,50,53,57,62]];
  const tau = 2*Math.PI;
  const notes = chords.map(chord => chord.map(n => tau*440*2**((n+index*2-69)/12)));
  let seed = 4;
  for(let i=0;i<count;i++) {
    const t=i/rate, b=t/beat, part=Math.floor(b/4), slot=Math.floor(b*2)%8;
    const c=notes[(part+index)%4], a=t%(beat/2), k=t%(beat*2);
    const f=c[[1,3,2,4,2,3,1,4][(slot+index)%8]]*(part>=4?2:1);
    const pluck=(Math.sin(f*a + .8*Math.sin(f*a*2)*Math.exp(-a*13))+.12*Math.sin(2*f*a))
      *Math.exp(-a*7)*Math.min(1,a*100)*.25;
    const bass=.2*Math.sin(k*c[0]/2)*Math.exp(-k*1.8)*Math.min(1,k*28);
    const kick=.25*Math.sin(260*k+24*(1-Math.exp(-32*k)))*Math.exp(-k*22);
    seed=(Math.imul(1664525,seed)+1013904223)>>>0;
    const hat=(seed/2147483648-1)*Math.exp(-a*66)*(slot%2?.05:.014);
    view.setInt16(44+i*2,(pluck+bass+kick+hat)*30000*Math.min(1,(count-i)/6000),true);
  }
  return new Blob([buffer],{type:'audio/wav'});
}
