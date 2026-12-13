// Isolated fixture tests for the document tree. No user files or network access.
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const assert = require('node:assert/strict');
const {Script} = require('node:vm');
const dom = new Script(fs.readFileSync(path.join(__dirname, '../tools/ivjs/document.js'), 'utf8'));
const render = html => dom.runInNewContext({__source: html}, {timeout: 500});

test('Nested selector, classes, attrs, style, entities and text escaping', () => {
  const out = render(`<main><p class="a b" id="x" style="color:red">a&amp;<b>b</b></p></main>
<script>
  const p = document.querySelector('main').querySelector('p.b');
  if(p !== document.getElementById('x')) throw new Error('identity');
  p.textContent += '<script>"';
  p.style.backgroundColor = '#f00';
  p.removeAttribute('class');
  p.setAttribute('title', '> "!');
</script>`);
  assert.equal(out.trim(), '<main><p id="x" style="color:red;background-color:#f00" title="&gt; &quot;!">a&amp;b&lt;script&gt;&quot;</p></main>');
});

test('Append and move elements in source order, document body and CSS', () => {
  assert.equal(render(`<style>p{color:red}</style><body><p></p><div></div></body><script>
    var span = document.createElement('SPAN');
    span.className = "j"; span.id = "ok";
    span.textContent = 'Abidjan';
    document.querySelector('p').appendChild(span);
  </script><script>document.body.appendChild(document.querySelector('#ok'));</script>`),
    '<style>p{color:red}</style><body><p></p><div></div><span class="j" id="ok">Abidjan</span></body>');
});

test('No modules, handlers, external scripts, comments or inserted scripts execute', () => {
  const fail = '<script>throw 4</script>';
  assert.equal(render(`<!--${fail}--><div onclick="throw 4"></div><script src="">throw 4</script>
<script type="module">throw 4</script><script type="application/json">throw 4</script>
<script src="data:text/javascript,throw 4">throw 4</script><script>
  let script = document.createElement('script');
  script.textContent = 'throw 4';
  document.body.appendChild(script);
</script>`).trim(), '<div></div>');
});

test('Reject tree cycles, malformed scripts and excessive nesting', () => {
  assert.throws(() => render('<div></div><script>let d=document.querySelector("div");d.appendChild(d)</script>'), /cycle/);
  assert.throws(() => render('<script>'), /unclosed/);
  assert.throws(() => render('<p>'.repeat(25)), /depth/);
});
