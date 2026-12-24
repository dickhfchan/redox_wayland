// express, lodash and axios on Redox. Each part checks its results and is timed.
'use strict';
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');
const { spawnSync } = require('node:child_process');
const { Worker } = require('node:worker_threads');

const tests = {
  'std-primes'() {
    const n = 5_000_000, composite = new Uint8Array(n + 1);
    let primes = 0;
    for (let i = 2; i <= n; i++) {
      if (composite[i]) continue;
      primes++;
      for (let j = i * i; j <= n; j += i) composite[j] = 1;
    }
    assert.equal(primes, 348_513);
  },
  async 'std-files-zlib-sha256'() {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'node-test-'));
    try {
      const data = Buffer.from('redox 記錄 '.repeat(200_000)), file = path.join(dir, 'a.gz');
      await fs.writeFile(file, zlib.gzipSync(data));
      const back = zlib.gunzipSync(await fs.readFile(file));
      const sha = (b) => crypto.createHash('sha256').update(b).digest('hex');
      assert.equal(sha(back), sha(data));
    } finally {
      await fs.rm(dir, { recursive: true });
    }
  },
  async 'std-worker-and-child'() {
    const worker = new Worker('require("worker_threads").parentPort.postMessage(6 * 7)', { eval: true });
    assert.equal(await new Promise((ok, bad) => worker.on('message', ok).on('error', bad)), 42);
    const child = spawnSync(process.execPath, ['-p', '6 * 7'], { encoding: 'utf8' });
    assert.equal(child.stdout, '42\n');
  },
  lodash() {
    const _ = require('lodash');
    const rows = _.range(200_000).map((i) => ({ id: i, group: `g${i % 7}`, value: i % 100 }));
    const sums = _(rows).groupBy('group').mapValues((g) => _.sumBy(g, 'value')).value();
    assert.equal(_.size(sums), 7);
    assert.equal(_.sum(_.values(sums)), 9_900_000);
    assert.deepEqual(_.map(_.orderBy(rows, ['value', 'id'], ['desc', 'asc']).slice(0, 2), 'id'), [99, 199]);
    const copy = _.cloneDeep(rows);
    assert.ok(_.isEqual(copy, rows) && copy[0] !== rows[0]);
  },
  async 'express-axios'() {
    const express = require('express'), axios = require('axios');
    const app = express();
    app.use(express.json());
    app.get('/item/:id', (req, res) => res.json({ id: Number(req.params.id), q: req.query.q }));
    app.post('/sum', (req, res) => res.json({ sum: req.body.reduce((a, b) => a + b, 0) }));
    app.get('/broken', () => { throw new Error('on purpose'); });
    app.use((err, req, res, next) => res.status(500).json({ error: err.message }));
    const server = await new Promise((ok, bad) => {
      const s = app.listen(0, '127.0.0.1', (err) => (err ? bad(err) : ok(s)));
    });
    try {
      const http = axios.create({ baseURL: `http://127.0.0.1:${server.address().port}`, timeout: 30_000 });
      for (let batch = 0; batch < 10; batch++) {
        await Promise.all(Array.from({ length: 20 }, async (_, i) => {
          const { data } = await http.get(`/item/${i}`, { params: { q: '中文 &' } });
          assert.deepEqual(data, { id: i, q: '中文 &' });
        }));
      }
      assert.equal((await http.post('/sum', [1, 2, 39])).data.sum, 42);
      await assert.rejects(http.get('/broken'), (e) => e.response.status === 500 && e.response.data.error === 'on purpose');
      await assert.rejects(http.get('/none'), (e) => e.response.status === 404);
    } finally {
      server.close();
      server.closeAllConnections();
    }
  },
  async 'axios-https'() {
    const { status, data } = await require('axios').get('https://example.com/', { timeout: 30_000 });
    assert.equal(status, 200);
    assert.match(data, /Example Domain/);
  },
};

(async () => {
  let failed = 0;
  for (const [name, test] of Object.entries(tests)) {
    const start = performance.now(), ms = () => `${Math.round(performance.now() - start)} ms`;
    try {
      await test();
      console.log(`PASS node ${name} ${ms()}`);
    } catch (e) {
      failed++;
      console.log(`FAIL node ${name} ${ms()}: ${String(e.stack).split('\n').slice(0, 3).join(' | ')}`);
    }
  }
  console.log(`node: ${failed ? 'FAILED' : 'OK'}`);
  process.exit(failed ? 1 : 0);
})();
