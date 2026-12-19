// Bake the original SVG art, glass, glyph runs and controls from live DOM elements.
// No reference image is read here. A patch contains only the pixels its element
// contributes over the previous layers, including antialiasing and filter fringes.
import { mkdirSync, writeFileSync } from 'node:fs';
import { PNG } from 'pngjs';
import { capture, launch } from './check.mjs';

const [width, height] = process.argv.slice(2).map(Number);
if (!Number.isInteger(width) || !Number.isInteger(height) ||
    width < 1280 || height < 800 || width > 1920 || height > 1200) throw Error('Unsupported viewport');
const dir = 'build/visual/' + width + 'x' + height;
mkdirSync(dir, {recursive: true});
const hits = [];
const names = [];
function layer(name, data, below) {
  const rgba = Buffer.from(data);
  let x0 = width, x1 = 0, y0 = height, y1 = 0;
  for (let i = 0; i < rgba.length; i += 4) {
    if (below && data.readUInt32LE(i) === below.readUInt32LE(i)) {
      rgba.writeUInt32LE(0, i);
      continue;
    }
    const x = i / 4 % width, y = Math.floor(i / 4 / width);
    x0 = Math.min(x, x0); x1 = Math.max(x, x1);
    y0 = Math.min(y, y0); y1 = Math.max(y, y1);
    // Native BGRX order, with byte 3 used as a coverage mask.
    rgba[i] = data[i+2]; rgba[i+2] = data[i];
  }
  if (x0 > x1) throw Error('Empty layer ' + name);
  const w = x1-x0+1, h = y1-y0+1;
  const buf = Buffer.alloc(8 + w*h*4);
  [x0,y0,w,h].forEach((v,i) => buf.writeUInt16LE(v, i*2));
  for (let y = 0; y < h; y++) {
    const at = ((y+y0)*width+x0)*4;
    rgba.copy(buf,8+y*w*4,at,at+w*4);
  }
  writeFileSync(dir+'/'+name+'.raw',buf);
  names.push(name);
  console.log(name,x0,y0,w,h);
}

async function bake(page, realm) {
  const shot = async () => PNG.sync.read(await page.screenshot()).data;
  const boxes = async (key, selector) => {
    const rects = await page.locator(selector).evaluateAll(els => els.map(el => {
      const {x,y,width,height} = el.getBoundingClientRect();
      return [x,y,width,height].map(Math.round);
    }));
    rects.forEach((rect,i) => hits.push([key,i,...rect].join(' ')));
  };
  await page.evaluate(() => clearTimeout(letterTimer));
  const home = await shot();
  await boxes('nav'+realm, '#realmNav button');
  // Peel off controls in reverse paint order, leaving the wallpaper independent.
  async function split(base, groups, frame) {
    for (const [name,selector] of groups) {
      await page.locator(selector).evaluateAll(els => els.forEach(el => el.style.visibility='hidden'));
      const under = await shot();
      layer(name,frame,under);
      frame = under;
    }
    layer(base,frame);
    await page.evaluate(() => document.querySelectorAll('[style]').forEach(el => el.style.removeProperty('visibility')));
  }
  const still = () => page.addStyleTag({content:'* {transition:none!important; animation:none!important}'});
  if (realm === 0) {
    await boxes('open','.th-btn');
    for (let i=0;i<10;i++) {
      if (i) await page.evaluate(n => thFocus(n),i);
      await boxes('card'+i,'.th-card');
      await split('sky'+i, [
        ['bar'+i,'#realmNav,.th-status,#theatre footer'],
        ['cards'+i,'.th-row,.th-rowlabel'],
        ['hero'+i,'.th-hero']
      ],i ? await shot() : home);
      if (!i) await still();
    }
  } else if (realm === 1) {
    await boxes('album','.ae-tile');
    await boxes('rail','#aeRail button');
    await boxes('play','.ae-player button');
    await boxes('side','.ae-side a');
    await boxes('search','.ae-head .tiny');
    await split('vale',[
      ['airbar','#realmNav,#aether footer'],['player','.ae-player'],
      ['rail','#aeRail'],['label','.ae-ornament'],['albums','#aeGrid'],
      ['library','.ae-win.main'],['weather','.ae-win.back']
    ],home);
    await still();
    const files = await page.addStyleTag({content:'.ae-content > *, .ae-side > *, .ae-player, .ae-ornament {visibility:hidden}'});
    await boxes('glass','.ae-win.main');
    layer('folders',await shot(),home);
    await files.evaluate(el => el.remove());
    for (let i=1;i<8;i++) {
      await page.evaluate(n => {
        const [title,author] = ALBUMS[n];
        document.querySelector('.ae-track b').textContent=title;
        document.querySelector('.ae-track span').textContent=author;
        document.querySelector('#aeCover').style.backgroundImage=landscapeURI('alb'+n,{});
      },i);
      layer('song'+i,await shot(),home);
    }
  } else {
    await boxes('slot','.slot:not(.empty)');
    await boxes('tabs','#kpTabs button');
    await boxes('letter','#letter');
    await split('night',[
      ['letter','#letter'],['keepbar','#realmNav,.kp-top,#keep footer'],
      ['inspect','.inspect'],['slots','#kpGrid'],['satchel','.satchel']
    ],home);
    await still();
    await page.evaluate(() => document.querySelector('#letter').classList.remove('show'));
    const normal = await shot();
    for (let i=1;i<12;i++) {
      await page.evaluate(n => kpSelect(n),i);
      layer('item'+i,await shot(),normal);
    }
    await page.evaluate(() => {kpSelect(0); openWheel();});
    const wheel = await shot();
    layer('pause',wheel,normal);
    for (let i=1;i<8;i++) {
      await page.evaluate(n => riteSelect(n),i);
      layer('rite'+i,await shot(),wheel);
    }
    await page.evaluate(() => closeWheel(false));
    for (const tab of ['archive','codex']) {
      await page.evaluate(t => kpSetTab(t),tab);
      if (tab === 'archive') {
        // Place real entries from Hydrogen's VFS on the map, never fictitious drives.
        await boxes('ledger','#ledger');
        await boxes('marker','.landmark .lm-ring');
        await page.addStyleTag({content:'.landmark,#ledger li,.map-sub {visibility:hidden}'});
      }
      layer(tab,await shot(),normal);
    }
  }
}
const browser = await launch();
try {
  for (let i=0;i<3;i++) await capture(browser,i,{width,height},page => bake(page,i));
  writeFileSync(dir+'/hits.txt',hits.join('\n')+'\n');
  writeFileSync(dir+'/layers.txt',names.join('\n')+'\n');
} finally { await browser.close(); }
