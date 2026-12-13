// Executed only by the explicit, one-shot web command in the ivOS JS process.
// This tree is for a passive ivweb rendering pass. It is not an HTML sanitizer.
(function (global, source) {
  "use strict";
  const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
  const voidTag = /^(area|base|br|col|embed|hr|img|input|link|meta|param|source|track|wbr)$/;
  function decode(s) {
    return s.replace(/&(amp|lt|gt|quot|apos|nbsp|#x[\da-f]+|#\d+);/gi, (raw, key) => {
      if (key[0] !== "#") return ({amp:"&", lt:"<", gt:">", quot:'"', apos:"'", nbsp:"\u00a0"})[key.toLowerCase()];
      const n = key[1].toLowerCase() === "x" ? parseInt(key.slice(2), 16) : +key.slice(1);
      return n > 0 && n <= 0x10ffff && (n < 0xd800 || n > 0xdfff) ? String.fromCodePoint(n) : "\ufffd";
    });
  }
  function escape(s) {
    return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }
  function selector(s) {
    const match = /^([a-z][\w-]*)?([#.])?([\w-]+)?$/i.exec(s);
    if (!match || !s || !!match[2] !== !!match[3]) throw new SyntaxError("selector");
    const tag = (match[1] || "").toLowerCase();
    return el => (!tag || el.tag === tag) && (!match[2] ||
      (match[2] === "#" ? el.id === match[3] : el.className.split(/\s+/).indexOf(match[3]) >= 0));
  }
  function find(el, test) {
    for (const child of el.nodes) {
      if (typeof child === "string") continue;
      if (test(child)) return child;
      const match = find(child, test);
      if (match) return match;
    }
    return null;
  }
  function css(el) {
    return Object.keys(el.style).map(k => k.replace(/[A-Z]/g, x => "-" + x.toLowerCase()) + ":" + el.style[k]).join(";");
  }
  function Element(name) {
    if (!/^[a-z][\w:-]*$/i.test(name)) throw new SyntaxError("element");
    this.tag = name.toLowerCase();
    this.attrs = Object.create(null);
    this.style = Object.create(null);
    this.nodes = [];
    this.parentNode = null;
  }
  Element.prototype = {
    get tagName() { return this.tag.toUpperCase(); },
    get id() { return this.attrs.id || ""; },
    set id(v) { this.setAttribute("id", v); },
    get className() { return this.attrs.class || ""; },
    set className(v) { this.setAttribute("class", v); },
    get textContent() {
      return this.nodes.map(n => typeof n === "string" ? n : n.textContent).join("");
    },
    set textContent(v) {
      for (const n of this.nodes) if (typeof n !== "string") n.parentNode = null;
      this.nodes = v == null ? [] : [String(v)];
    },
    appendChild(el) {
      if (!(el instanceof Element)) throw new TypeError("element");
      for (let p = this; p; p = p.parentNode) if (p === el) throw new TypeError("cycle");
      if (el.parentNode) {
        const old = el.parentNode.nodes;
        old.splice(old.indexOf(el), 1);
      }
      el.parentNode = this;
      this.nodes.push(el);
      return el;
    },
    querySelector(s) { return find(this, selector(s)); },
    getAttribute(k) {
      k = String(k).toLowerCase();
      if (k === "style" && Object.keys(this.style).length) return css(this);
      return own(this.attrs, k) ? this.attrs[k] : null;
    },
    removeAttribute(k) {
      k = String(k).toLowerCase();
      delete this.attrs[k];
      if (k === "style") this.style = Object.create(null);
    },
    setAttribute(k, v) {
      k = String(k).toLowerCase();
      if (!/^[\w:.-]+$/.test(k)) throw new SyntaxError("attribute");
      this.attrs[k] = String(v);
      if (k !== "style") return;
      this.style = Object.create(null);
      for (const rule of String(v).split(";")) {
        const i = rule.indexOf(":");
        if (i > 0) {
          const name = rule.slice(0,i).trim().replace(/-([a-z])/g, (_,c) => c.toUpperCase());
          this.style[name] = rule.slice(i+1).trim();
        }
      }
    }
  }
  const root = new Element("root");
  const scripts = [];
  let current = root, depth = 0;
  const tag = /<(\/?)([a-z][\w:-]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/i;
  const attr = /([\w:.-]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
  while (source) {
    if (source.startsWith("<!--")) {
      const end = source.indexOf("-->");
      source = end < 0 ? "" : source.slice(end + 3);
      continue;
    }
    if (/^<!doctype\b/i.test(source)) {
      const end = source.indexOf(">");
      if (end < 0) throw new SyntaxError("doctype");
      source = source.slice(end+1);
      continue;
    }
    const t = source[0] === "<" && tag.exec(source);
    if (!t || t.index !== 0) {
      const next = source.indexOf("<",1);
      current.nodes.push(decode(next < 0 ? source : source.slice(0,next)));
      source = next < 0 ? "" : source.slice(next);
      continue;
    }
    source = source.slice(t[0].length);
    const name = t[2].toLowerCase();
    if (t[1]) {
      for (let p = current; p !== root; p = p.parentNode) {
        if (p.tag === name) {
          while (current !== p.parentNode) { current = current.parentNode; depth--; }
          break;
        }
      }
      continue;
    }
    const el = new Element(name);
    let a;
    while ((a = attr.exec(t[3]))) {
      if (!own(el.attrs, a[1].toLowerCase())) el.setAttribute(a[1], a[2] || a[3] || a[4] || "");
    }
    if (name === "script" || name === "style" || name === "textarea" || name === "title" ||
        name === "iframe" || name === "noscript" || name === "template") {
      const end = new RegExp("</" + name + "\\s*>","i").exec(source);
      if (!end) throw new SyntaxError("unclosed " + name);
      const text = source.slice(0,end.index);
      source = source.slice(end.index + end[0].length);
      if (name === "script") {
        const type = (el.attrs.type || "").trim().toLowerCase();
        if (!own(el.attrs,"src") && !own(el.attrs,"nomodule") &&
            (!type || /^(text|application)\/(java|ecma)script$/.test(type))) scripts.push(text);
      } else if (name === "style" || name === "title" || name === "textarea") {
        current.appendChild(el).textContent = name === "style" ? text : decode(text);
      }
      continue;
    }
    current.appendChild(el);
    if (!voidTag.test(name) && !/\/\s*$/.test(t[3])) {
      if (++depth > 24) throw new RangeError("depth");
      current = el;
    }
  }
  global.document = {
    body: root.querySelector("body") || root,
    getElementById: id => find(root, el => el.id === String(id)),
    querySelector: s => root.querySelector(s),
    createElement: name => new Element(String(name))
  };
  for (const code of scripts) (0,eval)(code);
  function render(el, level) {
    if (typeof el === "string") return escape(el);
    if (level > 24) throw new RangeError("depth");
    if (el.tag === "script") return "";
    const children = () => el.nodes.map(n => render(n,level+1)).join("");
    if (el === root) return children();
    let out = "<" + el.tag;
    if (Object.keys(el.style).length) el.attrs.style = css(el);
    for (const k of Object.keys(el.attrs)) {
      if (!/^on/i.test(k)) out += " " + k + '="' + escape(el.attrs[k]) + '"';
    }
    out += ">";
    if (voidTag.test(el.tag)) return out;
    return out + children() + "</" + el.tag + ">";
  }
  return render(root,0);
})(globalThis,globalThis.__source)
