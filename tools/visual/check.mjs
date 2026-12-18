import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import pixelmatch from 'pixelmatch';

const root = fileURLToPath(new URL('../../', import.meta.url));
const output = join(root, 'build', 'visual');
const viewport = { width: 1600, height: 1000 };
const references = [
  ['theatre', 'db5c381d544c62568d63e98f31b58b41a9002e0af77a7e46ae5aec4bdd3a3ed4'],
  ['aether', 'b3a947cf46b7c007f58f3be807bc36f33160c9ae2635cbffc3b56c124d9a11b7'],
  ['keep', 'f6203517cf7ad38f8f917cf962e82727673e323f9c1080bf355d1234ac908a09'],
];

async function capture(browser, index) {
  const page = await browser.newPage({ viewport, deviceScaleFactor: 1, locale: 'en-IN', timezoneId: 'UTC' });
  try {
    // No network font fallback or changes to the interactive prototype.
    const css = readFileSync(join(output, 'fonts', 'fonts.css'));
    await page.route(/^https?:/, route => route.request().url().startsWith('https://fonts.googleapis.com/css2?')
      ? route.fulfill({ contentType: 'text/css', body: css })
      : route.abort());
    const minute = index === 2 ? '10' : '06';
    await page.clock.setFixedTime(new Date(`2026-11-23T00:${minute}:00Z`));
    const url = pathToFileURL(join(root, 'design-lab', 'index.html'));
    url.searchParams.set('realm', index);
    await page.goto(url.href);
    await page.evaluate(() => document.fonts.ready);
    if (index === 0) {
      // Pausing changes Chrome's raster scale. Keep the zoom composited at the
      // reference frame of the eight-second CSS transition.
      await page.locator('.th-art.a').evaluate(el => {
        const zoom = el.getAnimations().find(a => a.transitionProperty === 'transform');
        zoom.playbackRate = 0.000001;
        zoom.currentTime = 599.97;
      });
    }
    if (index === 2) {
      await page.locator('#letter.show').waitFor({ timeout: 5000 });
    }
    await page.evaluate(async () => {
      await Promise.all(document.getAnimations().filter(a =>
        a.effect.getTiming().duration < 8000).map(a => a.finished));
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    });
    return await page.screenshot();
  } finally {
    await page.close();
  }
}

export function compare(reference, actual) {
  const { width, height } = viewport;
  for (const png of [reference, actual]) {
    if (png.width !== width || png.height !== height) throw Error('Expected 1600x1000, no resizing allowed');
  }
  const diff = new PNG(viewport);
  // Direct RGBA equality is authoritative. Pixelmatch only provides the visual overlay.
  let count = 0;
  for (let i = 0; i < actual.data.length; i += 4) {
    if (reference.data.readUInt32LE(i) !== actual.data.readUInt32LE(i)) count++;
  }
  pixelmatch(reference.data, actual.data, diff.data, width, height, { threshold: 0, includeAA: true });
  return { count, diff };
}

async function run(mode) {
  if (!['lab', 'qemu'].includes(mode)) throw Error('Expected lab or qemu');
  const dir = join(output, mode);
  mkdirSync(dir, { recursive: true });
  if (mode === 'qemu') {
    const missing = references.map(([name]) => name + '.png').filter(file => !existsSync(join(dir, file)));
    if (missing.length) throw Error(`Missing OS captures in ${dir}: ${missing.join(', ')}`);
  }
  const browser = mode === 'lab' ? await chromium.launch({
    executablePath: join(output, 'browser', 'chrome-headless-shell-win64', 'chrome-headless-shell.exe'),
    args: ['--disable-gpu', '--disable-partial-raster'],
  }) : null;
  try {
    console.log(mode, browser?.version() ?? 'QEMU frames');
    for (const [i, [name, sha]] of references.entries()) {
      const original = readFileSync(join(root, 'docs', 'screenshots', `design-lab-${i}-${name}.png`));
      if (createHash('sha256').update(original).digest('hex') !== sha) throw Error('Changed reference ' + name);
      const path = join(dir, name + '.png');
      const frame = browser ? await capture(browser, i) : readFileSync(path);
      if (browser) writeFileSync(path, frame);
      const { count, diff } = compare(PNG.sync.read(original), PNG.sync.read(frame));
      writeFileSync(join(dir, name + '-diff.png'), PNG.sync.write(diff));
      console.log(name, count, 'different pixels out of 1600000');
      if (count) process.exitCode = 1;
    }
  } finally {
    await browser?.close();
  }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  await run(process.argv[2]);
}
