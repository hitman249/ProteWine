// Спайк-приложение: проверяет связку QuickJS ↔ GPUI.
// Формат applyBatch тот же, что у gpuix-native.

const payloads = [];

const rendererId = core.gpui.create((json) => {
  const payload = JSON.parse(json);
  payloads.push(payload);
  core.os && console.log('event', payload.eventType, 'element', payload.elementId);
});

core.gpui.init(rendererId, JSON.stringify({
  title: 'ProteWine · GPUI + QuickJS',
  width: 1280,
  height: 720,
  focus: true,
}));

const batch = [
  ['createElement', 1, 'div'],
  ['setStyle', 1, {
    width: '100%',
    height: '100%',
    display: 'flex',
    flexDirection: 'column',
    alignItems: 'center',
    justifyContent: 'center',
    backgroundColor: '#101418',
    gap: 24,
  }],
  ['createElement', 2, 'text'],
  ['setText', 2, 'ProteWine'],
  ['setStyle', 2, {fontSize: 56, fontWeight: 'bold', color: '#e6c07b'}],
  ['appendChild', 1, 2],
  ['createElement', 3, 'text'],
  ['setText', 3, 'GPUI renders in a worker thread, QuickJS owns the main thread'],
  ['setStyle', 3, {fontSize: 20, color: '#9aa6b2'}],
  ['appendChild', 1, 3],
  ['createElement', 4, 'div'],
  ['setStyle', 4, {
    width: 320,
    height: 64,
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    backgroundColor: '#2b3a55',
    borderRadius: 12,
  }],
  ['createElement', 5, 'text'],
  ['setText', 5, 'click me'],
  ['setStyle', 5, {fontSize: 24, color: '#ffffff'}],
  ['appendChild', 4, 5],
  ['appendChild', 1, 4],
  ['setEventListener', 4, 'click', true],
  ['setRoot', 1],
];

const destroyed = core.gpui.applyBatch(rendererId, JSON.stringify(batch));
console.log('batch applied, destroyed =', destroyed);

let ticks = 0;
let clicks = 0;

function frame() {
  ticks += 1;
  const running = core.gpui.tick(rendererId);
  clicks = payloads.filter((payload) => payload.eventType === 'click').length;
  if (payloads.length > 0) {
    console.log('tick', ticks, 'events so far', payloads.length);
  }
  if (!running) {
    console.log('window closed after', ticks, 'ticks, clicks =', clicks);
    core.quit(0);
    return;
  }
setTimeout(frame, 8);
}

(async () => {
  console.log('types', typeof core.internal.fs, typeof core.fs.tmpDir, typeof console.log, typeof setTimeout);
  const dir = await core.fs.tmpDir();
  const file = core.path.join(dir, 'protewine-spike.txt');
  await core.fs.saveFile(file, 'hello');
  console.log('read', await core.fs.readFile(file));
  console.log('stat size', (await core.fs.stat(file)).size);
  console.log('md5', core.hash.md5('abc'));
  console.log('md5file', await core.fs.md5(file));
  console.log('glob count', (await core.fs.glob(core.path.join(dir, 'protewine-spike*'))).length);
  console.log('exec', await core.process.exec('echo hi'));
  const proc = await core.process.spawn('sh', ['-c', 'echo line1; echo line2']);
  proc.stdout((line) => console.log('stdout', line));
  console.log('proc text', await proc.text());
  await proc.wait();
  console.log('proc exit', proc.exitCode);
  await core.fs.rm(file);
  console.log('core test done');
})().catch((error) => console.log('core test failed:', error && error.message, error && error.stack));

setTimeout(frame, 8);
