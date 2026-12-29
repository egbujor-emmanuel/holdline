// Makes the pictures of the README from the drawing in stage.html and the figures in ../../results.
//   npm install && node make.mjs            needs Chrome and ffmpeg
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { chromium } from 'playwright-core';
const HERE = import.meta.dirname, OUT = `${HERE}/../images`, TYPES = { html: 'text/html', woff2: 'font/woff2' };
const log = readFileSync(`${HERE}/../../results/server_lost-1.log`, 'utf8');
const lost = log.match(/until all answer again\s+own\s+(\d) of (\d).*?silence\s+([\d.]+)/), plain = log.match(/until all answer again\s+shared\s+(\d) of/);
if (lost[1] !== lost[2] || plain[1] !== '0') throw new Error('the run does not say what the picture shows');
/** What a trial says of the machine with Holdline, over all the runs of it that are here. */
const files_ = readdirSync(`${HERE}/../../results`), all = (trial, phase) => files_.filter(f => new RegExp(`^${trial}-\\d+\\.log$`).test(f)).map(f => {
  const m = readFileSync(`${HERE}/../../results/${f}`, 'utf8').match(new RegExp(`${phase}\\s+own\\s+(\\d+) of (\\d+).*?silence\\s+([\\d.]+)`));
  if (!m || m[1] !== m[2]) throw new Error(`${f} does not say that every connection went on`); return Number(m[3]);
});
const half = 'its server lost, its rescue killed half way', back = 'from the cut until all answer again';
const runs = [
  ['Moved live, and the old server lost', all('moved', 'the server moved off is lost'), '0 of 6 are left'],
  ['The node at the way out cut off', all('moved', 'the node with the address is cut off'), 'not on its way'],
  ['The node at the way out loses power', all('moved', 'the node with the address is lost'), 'not on its way'],
  ['Its server loses power', all('server_lost', back), '0 of 6 are left'],
  ['Moved to and fro twelve times, then that', all('to_and_fro', back), ''],
  ['Its server cut off, and running on', all('cut_off', back), ''],
  ['virtax stops there, and goes on later', all('stalled', 'until all answer again'), ''],
  ...[['planned', 'noted its plan'], ['stopped', 'stopped the old one'], ['removed', 'removed the old one'], ['queued', 'made the copy']].map(([w, s]) => [`Rescuer killed once it has ${s}`, all(`rough-${w}`, half), '']),
].map(([name, own, plain]) => ({ name, own, plain }));
const count = runs[3].own.length, DATA = { silence: Number(lost[3]), runs, runsTitle: `Every connection went on, in each of ${count} runs` };
const files = createServer((q, r) => { const f = HERE + decodeURI(new URL(q.url, "http://x").pathname); let body; try { body = readFileSync(f); } catch { return r.writeHead(404).end(); } r.writeHead(200, { "content-type": TYPES[f.split(".").pop()] ?? "text/plain" }).end(body); }).listen(0);
const browser = await chromium.launch({ channel: 'chrome', headless: true, args: ['--hide-scrollbars'] });
const page = await (await browser.newContext({ viewport: { width: 1280, height: 640 }, deviceScaleFactor: 1 })).newPage();
page.on('pageerror', e => { throw e; });
await page.goto(`http://127.0.0.1:${files.address().port}/stage.html`); await page.evaluate(() => window.ready);
mkdirSync(OUT, { recursive: true });
/** One frame at a time: the drawing is asked how it looks at that moment. */
async function moving(scene, seconds, fps = 12) {
  const dir = `${HERE}/frames`; rmSync(dir, { recursive: true, force: true }); mkdirSync(dir);
  for (let i = 0; i < seconds * fps; i++) { await page.evaluate(([s, t, d]) => window.draw(s, t, d), [scene, i / fps, DATA]); await page.screenshot({ path: `${dir}/${String(i).padStart(3, '0')}.png` }); }
  const palette = 'scale=1000:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=32:stats_mode=full[p];[b][p]paletteuse=dither=none';
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-framerate', String(fps), '-i', `${dir}/%03d.png`, '-vf', palette, '-loop', '0', `${OUT}/${scene}.gif`]);
}
const still = async scene => { await sharp.evaluate(([s, d]) => window.draw(s, 0, d), [scene, DATA]); await sharp.locator('#s').screenshot({ path: `${OUT}/${scene}.png` }); };
const sharp = await (await browser.newContext({ viewport: { width: 1280, height: 640 }, deviceScaleFactor: 1.5 })).newPage();
await sharp.goto(page.url()); await sharp.evaluate(() => window.ready);
const want = process.argv[2];
if (!want || want === 'how') await still('how');
if (!want || want === 'runs') await still('runs');
if (!want || want === 'play') await moving('play', 7.5);
await browser.close(); files.close();
