// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

// Replays task events and a fake Vikunja through tools/n8n/vikunja.json without n8n or Vikunja
//
// This is NOT n8n and the fake is NOT Vikunja. It is a small interpreter of the node types the file uses
// (Execute Workflow Trigger, Schedule Trigger, Code with several outputs, If, Data Table, HTTP Request with
// pagination), written from n8n's source (the parameter names are cited in vikunja.md), and a fake of the
// four Vikunja routes the file calls (`GET /projects`, `PUT /projects/{id}/tasks`, `POST /tasks/bulk`,
// `DELETE /tasks/{id}`, `GET /tasks` with `filter=updated > now-…`) written from Vikunja's published API
// description and source (`pkg/models/tasks.go`, v2.7.1). It runs the file's own Code nodes and expressions, so
// a wrong body, a wrong reference or a loop shows here. It cannot show that n8n accepts the file or that a real
// Vikunja answers as the fake does. It keeps its own copy of the interpreter so that the other replays stay as
// they were.
//
//   node tools/n8n/replay_vikunja.mjs [--workflow FILE] [--commands FILE]    exit status 0 = every scenario passed
// `--commands` writes every batch the workflow queued as the pull answer the receiver would send (one JSON line each).
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const examples = join(here, '../../docs/outlet/examples');
const example = (name) => JSON.parse(readFileSync(join(examples, name), 'utf8'));
const arg = (flag) => {
  const at = process.argv.indexOf(flag);
  return at > 0 ? process.argv[at + 1] : undefined;
};
const workflow = JSON.parse(readFileSync(arg('--workflow') ?? join(here, 'vikunja.json'), 'utf8'));

const BASE = 'https://vikunja.example.test/api/v1';
const NONE = '0001-01-01T00:00:00Z';
const DAY = 86_400_000;
const answers = []; // every queued batch, as the receiver would answer it
let current = '';

// Vikunja, as far as the workflow touches it.
class FakeVikunja {
  constructor({ pageSize = 50 } = {}) {
    this.pageSize = pageSize;
    this.clock = Date.parse('2026-11-03T12:00:00Z');
    this.projects = [
      { id: 1, title: 'Inbox', is_archived: false },
      { id: 2, title: 'Work', is_archived: false },
      { id: 3, title: 'Old', is_archived: true },
      { id: 4, title: 'Home & Garden', is_archived: false },
    ];
    this.tasks = new Map();
    this.nextId = 40;
    this.requests = [];
    this.down = null; // an HTTP status every request answers with
    this.credentials = 0;
  }

  stamp() {
    this.clock += 1000;
    return new Date(this.clock).toISOString();
  }

  add(task) {
    const id = task.id ?? ++this.nextId;
    const t = { id, title: '', description: '', done: false, priority: 0, due_date: NONE, project_id: 1, created: this.stamp(), ...task, id };
    t.updated = this.stamp();
    this.tasks.set(id, t);
    return t;
  }

  // what the user does in Vikunja
  edit(id, patch) {
    Object.assign(this.tasks.get(id), patch, { updated: this.stamp() });
  }

  pageOf(list, qs) {
    const page = Number(qs.page ?? 1);
    return list.slice((page - 1) * this.pageSize, page * this.pageSize);
  }

  handle({ method, url, qs, body }) {
    this.requests.push({ method, path: url.slice(BASE.length), qs, body });
    if (this.down) throw Object.assign(new Error(`status ${this.down}`), { httpCode: String(this.down) });
    assert.ok(url.startsWith(BASE + '/'), `a request to Vikunja: ${url}`);
    const path = url.slice(BASE.length);
    let m;
    if (method === 'GET' && path === '/projects') return this.pageOf(this.projects, qs);
    if (method === 'GET' && path === '/tasks') {
      const f = /^updated > now-(\d+)([hd])$/.exec(qs.filter ?? '');
      assert.ok(f, `a filter this fake knows: ${qs.filter}`);
      const since = this.clock - Number(f[1]) * (f[2] === 'd' ? DAY : 3_600_000);
      assert.equal(qs.sort_by, 'id');
      const hits = [...this.tasks.values()].filter((t) => Date.parse(t.updated) > since).sort((a, b) => a.id - b.id);
      return this.pageOf(hits, qs);
    }
    if (method === 'PUT' && (m = /^\/projects\/(\d+)\/tasks$/.exec(path))) {
      assert.ok(this.projects.some((p) => p.id === Number(m[1])), `project ${m[1]} exists`);
      assert.ok(typeof body.title === 'string' && body.title.length > 0, 'a title');
      return this.add({ ...body, project_id: Number(m[1]) });
    }
    if (method === 'POST' && path === '/tasks/bulk') {
      const allowed = ['title', 'description', 'done', 'due_date', 'priority', 'project_id'];
      assert.ok(body.fields.every((f) => allowed.includes(f)), `fields Vikunja knows: ${body.fields}`);
      return body.task_ids.map((id) => {
        const t = this.tasks.get(id);
        if (!t) throw Object.assign(new Error('The task does not exist.'), { httpCode: '404' });
        for (const f of body.fields) t[f] = body.values[f];
        t.updated = this.stamp();
        return t;
      });
    }
    if (method === 'DELETE' && (m = /^\/tasks\/(\d+)$/.exec(path))) {
      if (!this.tasks.delete(Number(m[1]))) throw Object.assign(new Error('The task does not exist.'), { httpCode: '404' });
      return { message: 'Successfully deleted.' };
    }
    throw new Error(`the fake Vikunja has no ${method} ${path}`);
  }
}

class Flow {
  // `settings` overrides what the Settings node returns (what the user edits there).
  constructor(settings = {}, vk = new FakeVikunja()) {
    this.wf = structuredClone(workflow);
    this.byName = new Map(this.wf.nodes.map((n) => [n.name, n]));
    this.settings = { base: BASE, ...settings };
    this.vk = vk;
    this.tables = { nota_vikunja: [], nota_commands: [] };
    this.clock = 0;
    this.out = {};
    this.runs = {};
  }

  // One call of the sub-flow: the events the receiver hands over, one item per event.
  call(events) {
    this.start('When Executed by Another Workflow', events.map((e) => ({ json: structuredClone(e) })));
  }

  poll() {
    this.start('Every 10 minutes', [{ json: { timestamp: new Date(this.vk.clock).toISOString() } }]);
  }

  start(name, items) {
    this.out = {};
    this.runs = {};
    this.out[name] = [items];
    this.follow(name, [items]);
  }

  follow(name, outputs) {
    const conns = this.wf.connections[name]?.main ?? [];
    outputs.forEach((items, idx) => {
      if (items.length === 0) return;
      for (const c of conns[idx] ?? []) this.run(c.node, items);
    });
  }

  scope(json, extra = {}) {
    const $ = (name) => ({
      first: (b = 0) => this.out[name][b][0],
      all: (b = 0) => this.out[name][b],
    });
    return { $json: json, $, ...extra };
  }

  expr(value, json, extra = {}) {
    if (typeof value !== 'string' || !value.startsWith('=')) return value;
    const s = this.scope(json, extra);
    const calc = (code) => new Function(...Object.keys(s), `return (${code});`)(...Object.values(s));
    const body = value.slice(1);
    const whole = body.match(/^\{\{([\s\S]*)\}\}$/);
    if (whole && !whole[1].includes('}}')) return calc(whole[1]);
    return body.replace(/\{\{([\s\S]*?)\}\}/g, (_, code) => String(calc(code)));
  }

  test(spec, json) {
    const results = spec.conditions.conditions.map((c) => {
      const left = this.expr(c.leftValue, json);
      const { type, operation } = c.operator;
      if (type === 'string' && operation === 'equals') return String(left) === c.rightValue;
      throw new Error(`replay: operator ${type}/${operation} is not interpreted`);
    });
    return spec.conditions.combinator === 'or' ? results.some(Boolean) : results.every(Boolean);
  }

  run(name, items) {
    const node = this.byName.get(name);
    const p = node.parameters;
    const runIndex = (this.runs[name] = (this.runs[name] ?? -1) + 1);
    let outputs;
    switch (node.type) {
      case 'n8n-nodes-base.code': {
        assert.equal(p.mode ?? 'runOnceForAllItems', 'runOnceForAllItems');
        const s = this.scope({});
        const input = { all: () => items, first: () => items[0] };
        const result = new Function('$input', '$', '$runIndex', p.jsCode)(input, s.$, runIndex);
        outputs = result.length > 0 && Array.isArray(result[0]) ? result : [result];
        if (name === 'Settings') outputs[0] = outputs[0].map((i) => ({ json: { ...i.json, cfg: { ...i.json.cfg, ...this.settings } } }));
        break;
      }
      case 'n8n-nodes-base.if': {
        const yes = items.filter((i) => this.test(p, i.json));
        outputs = [yes, items.filter((i) => !yes.includes(i))];
        break;
      }
      case 'n8n-nodes-base.dataTable':
        outputs = [this.dataTable(node, items)];
        break;
      case 'n8n-nodes-base.httpRequest':
        outputs = [this.http(node, node.executeOnce ? items.slice(0, 1) : items)];
        break;
      default:
        throw new Error(`replay: node type ${node.type} is not interpreted`);
    }
    for (const o of outputs) for (const i of o) assert.ok(i && typeof i.json === 'object', `${name}: an item is {json}`);
    this.out[name] = outputs;
    this.follow(name, outputs);
  }

  http(node, items) {
    const p = node.parameters;
    assert.equal(p.authentication, 'genericCredentialType');
    assert.equal(p.genericAuthType, 'httpHeaderAuth');
    assert.ok(node.credentials.httpHeaderAuth, 'a credential, by name');
    const out = [];
    for (const item of items) {
      const method = this.expr(p.method, item.json);
      const url = this.expr(p.url, item.json);
      const qs = {};
      for (const q of p.queryParameters?.parameters ?? []) qs[q.name] = this.expr(q.value, item.json);
      let body;
      if (p.sendBody) {
        assert.equal(p.contentType, 'json');
        assert.equal(p.specifyBody, 'json');
        body = JSON.parse(this.expr(p.jsonBody, item.json));
      }
      try {
        const page = p.options?.pagination?.pagination;
        if (!page) {
          const r = this.vk.handle({ method, url, qs, body });
          for (const x of Array.isArray(r) ? r : [r]) out.push({ json: structuredClone(x) });
          continue;
        }
        assert.equal(page.paginationMode, 'updateAParameterInEachRequest');
        assert.equal(page.paginationCompleteWhen, 'other');
        assert.ok(page.limitPagesFetched && page.maxRequests > 0, 'a cap on the pages');
        for (let count = 0; count < page.maxRequests; count += 1) {
          const q = { ...qs };
          for (const prm of page.parameters.parameters) {
            assert.equal(prm.type, 'qs');
            q[prm.name] = this.expr(prm.value, item.json, { $pageCount: count });
          }
          const body2 = this.vk.handle({ method, url, qs: q });
          out.push(...body2.map((x) => ({ json: structuredClone(x) })));
          if (this.expr(page.completeExpression, item.json, { $response: { body: body2 } })) break;
        }
      } catch (e) {
        if (node.onError !== 'continueRegularOutput') throw e;
        out.push({ json: { error: { message: e.message, httpCode: e.httpCode } } }); // n8n's error item
      }
    }
    if (node.alwaysOutputData && out.length === 0) out.push({ json: {} });
    return out;
  }

  rows(name) {
    return this.tables[name];
  }

  dataTable(node, items) {
    const p = node.parameters;
    assert.equal(p.resource, 'row');
    const table = this.rows(p.dataTableId.value);
    assert.ok(table, `a table the replay knows: ${p.dataTableId.value}`);
    const out = [];
    for (const item of node.executeOnce ? items.slice(0, 1) : items) {
      const match = (r) => (p.filters?.conditions ?? []).every((c) => String(r[c.keyName]) === String(this.expr(c.keyValue, item.json)));
      const values = () => Object.fromEntries(Object.entries(p.columns.value).map(([c, v]) => [c, this.expr(v, item.json)]));
      if (p.operation === 'get') {
        assert.equal(p.returnAll, true);
        out.push(...table.filter(match));
      } else if (p.operation === 'insert' || p.operation === 'upsert') {
        const v = values();
        for (const x of Object.values(v)) assert.equal(typeof x, 'string', 'every column is a string');
        const found = p.operation === 'upsert' ? table.filter(match) : [];
        if (p.dataTableId.value === 'nota_commands' && p.operation === 'insert') {
          assert.ok(!table.some((r) => r.batch === v.batch), `the batch id ${v.batch} is new`);
          answers.push({ scenario: current, body: { format: 1, commands: { batch: v.batch, items: JSON.parse(v.items) } } });
        }
        if (found.length) found.forEach((r) => (Object.assign(r, v), out.push(r)));
        else {
          const row = { id: table.length + 1, createdAt: ++this.clock, ...v };
          table.push(row);
          out.push(row);
        }
      } else throw new Error(`replay: Data Table ${p.operation} is not interpreted`);
    }
    const shown = out.map((r) => ({ json: { ...r } }));
    if (node.alwaysOutputData && shown.length === 0) shown.push({ json: {} });
    return shown;
  }

  // the commands queued so far, flattened, with the batch each came in
  queued() {
    return this.tables.nota_commands.flatMap((r) => JSON.parse(r.items).map((c) => ({ ...c, batch: r.batch })));
  }
}

// ---- the events ----

const base = example('event.task-changed.json'); // source outlet, op done, ref vk:42, a series
let serial = 0;
const task = (id, data = {}, extra = {}) => {
  const e = {
    ...base,
    id: `e-${++serial}`,
    source: 'voice',
    op: 'created',
    data: { ...base.data, id, title: `Task ${id}`, done: false, done_at: null, ref: null, series: null, ...data },
    ...extra,
  };
  delete e.command;
  return e;
};

function scenario(name, fn) {
  current = name;
  fn();
  console.log(`ok   ${name}`);
}

// the receiver marks a batch done at the pull after the one that carried it
const taken = (flow) => flow.tables.nota_commands.forEach((r) => (r.state = 'done'));
const row = (flow, key) => flow.tables.nota_vikunja.find((r) => r.item === key);
const key7 = '7:2026-10-14T17:48:20Z';
const ref = (n) => `vk:${n}`;

scenario('a task made by voice is created in Vikunja, and the device is told its Vikunja id by set_ref', () => {
  const f = new Flow();
  f.call([task(7)]);
  assert.equal(f.vk.requests.filter((r) => r.method === 'PUT').length, 1);
  const put = f.vk.requests.find((r) => r.method === 'PUT');
  assert.equal(put.path, '/projects/2/tasks'); // the device's project is `Work`
  assert.deepEqual(put.body, {
    title: 'Task 7',
    description: '<p>with the PDF attached</p>',
    priority: 4,
    due_date: '2026-10-23T13:00:00.000Z', // 15:00 in Europe/Berlin, summer time
  });
  const made = [...f.vk.tasks.values()][0];
  assert.equal(made.id, 41);
  assert.deepEqual(f.queued().map(({ batch, ...c }) => c), [{ id: '1', op: 'set_ref', item: 'task', target: { id: 7 }, ref: ref(41) }]);
  assert.match(f.tables.nota_commands[0].batch, /^vk-[a-z0-9]+-0-0$/);
  assert.equal(f.tables.nota_commands[0].state, 'queued');
  const r = row(f, key7);
  assert.equal(r.vk, '41');
  assert.equal(r.state, 'pending');
  assert.equal(r.changed, base.data.changed);
  assert.equal(r.zone, 'Europe/Berlin');
  assert.equal(r.sig, JSON.stringify(['Task 7', false, '2026-10-23T13:00:00.000Z', 4]));
});

scenario('the reference fits the device (128 bytes) and has the form vk:<id>', () => {
  const f = new Flow();
  f.call([task(7)]);
  for (const c of f.queued()) assert.match(c.ref, /^vk:[0-9]{1,12}$/);
});

scenario('the same task sent again (Send existing data) is updated, not created twice, and not told again', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, {}, { op: 'snapshot' })]);
  assert.equal(f.vk.tasks.size, 1);
  assert.equal(f.vk.requests.filter((r) => r.method === 'PUT').length, 1);
  assert.equal(f.queued().length, 1);
  assert.equal(row(f, key7).state, 'pending');
});

scenario('created and changed in one request: one task, made from the last state', () => {
  const f = new Flow();
  f.call([task(7), task(7, { title: 'Later title', priority: 1 }, { op: 'changed' })]);
  assert.equal(f.vk.tasks.size, 1);
  assert.equal([...f.vk.tasks.values()][0].title, 'Later title');
  assert.equal(f.queued().length, 1);
});

scenario('a task done or deleted before it ever reached Vikunja is not copied', () => {
  const f = new Flow();
  f.call([task(7, { done: true, done_at: '2026-11-01T10:00:00Z' }, { op: 'done' })]);
  f.call([task(8), task(8, {}, { op: 'deleted' })]);
  assert.equal(f.vk.requests.filter((r) => r.method !== 'GET').length, 0);
  assert.equal(f.queued().length, 0);
});

scenario('the project is mapped by name (Inbox too, when Vikunja has one); an unknown name and an archived project use the default', () => {
  const f = new Flow({ default_project: 4 });
  f.call([task(1, { project: 'work' }), task(2, { project: 'Nowhere' }), task(3, { project: 'Inbox' }), task(4, { project: 'Old' })]);
  const puts = f.vk.requests.filter((r) => r.method === 'PUT').map((r) => r.path);
  assert.deepEqual(puts, ['/projects/2/tasks', '/projects/4/tasks', '/projects/1/tasks', '/projects/4/tasks']);
});

scenario('the projects are read over several pages', () => {
  const f = new Flow({}, new FakeVikunja({ pageSize: 2 }));
  f.call([task(4, { project: 'Home & Garden' })]);
  assert.equal(f.vk.requests.filter((r) => r.path === '/projects').length, 3); // 2 + 2 + empty
  assert.equal(f.vk.requests.find((r) => r.method === 'PUT').path, '/projects/4/tasks');
});

scenario('a task with no date, no description and no project change is made without them', () => {
  const f = new Flow();
  f.call([task(7, { due: null, description: '', priority: 0, project: 'Inbox' })]);
  assert.deepEqual(f.vk.requests.find((r) => r.method === 'PUT').body, { title: 'Task 7', description: '', priority: 0 });
});

scenario('a whole-day due is noon in the device zone; winter time shifts it', () => {
  const f = new Flow();
  f.call([task(7, { due: { date: '2026-12-24', time: null, zone: 'Europe/Berlin' } })]);
  assert.equal(f.vk.requests.find((r) => r.method === 'PUT').body.due_date, '2026-12-24T11:00:00.000Z');
});

scenario('a description is escaped HTML, one paragraph a line', () => {
  const f = new Flow();
  f.call([task(7, { description: 'Pay <b>now</b> & later\nsecond line' })]);
  assert.equal(f.vk.requests.find((r) => r.method === 'PUT').body.description, '<p>Pay &lt;b&gt;now&lt;/b&gt; &amp; later</p><p>second line</p>');
});

scenario('a change on the device updates only the named fields of the linked task, over the bulk route', () => {
  const f = new Flow();
  f.call([task(7)]);
  const id = 41;
  f.vk.edit(id, { percent_done: 0.5, hex_color: 'ff0000' }); // fields the workflow must not touch
  f.call([task(7, { title: 'Renamed', ref: ref(id), done: true, done_at: '2026-11-02T09:00:00Z', changed: '2026-11-02T09:00:00Z' }, { op: 'done' })]);
  const bulk = f.vk.requests.filter((r) => r.path === '/tasks/bulk');
  assert.equal(bulk.length, 1);
  assert.deepEqual(bulk[0].body.task_ids, [id]);
  assert.deepEqual(bulk[0].body.fields, ['title', 'description', 'done', 'priority', 'due_date', 'project_id']);
  const t = f.vk.tasks.get(id);
  assert.equal(t.title, 'Renamed');
  assert.equal(t.done, true);
  assert.equal(t.percent_done, 0.5);
  assert.equal(t.hex_color, 'ff0000');
  const r = row(f, key7);
  assert.equal(r.state, 'linked');
  assert.equal(r.changed, '2026-11-02T09:00:00Z');
  assert.equal(f.queued().length, 1); // still only the first set_ref
});

scenario('what the device wrote to Vikunja is not sent back (no loop), and neither is a pending task', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.poll(); // the task is pending: no reference on the device yet
  assert.equal(f.queued().length, 1);
  f.call([task(7, { ref: ref(41), title: 'Renamed' }, { op: 'changed' })]);
  f.poll();
  f.poll();
  assert.equal(f.queued().length, 1, 'only the set_ref');
  assert.ok(f.vk.requests.some((r) => r.method === 'GET' && r.path === '/tasks'));
});

scenario('a task still pending (no reference on the device yet) is not read back; once linked, its change is', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.vk.edit(41, { done: true });
  f.poll();
  assert.equal(f.queued().length, 1, 'only the set_ref');
  f.call([task(7, { ref: ref(41), changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  assert.equal(f.vk.tasks.get(41).done, false, 'the device state is written to Vikunja first');
  f.vk.edit(41, { done: true });
  f.poll();
  assert.deepEqual(f.queued().filter((c) => c.op !== 'set_ref').map((c) => c.op), ['done']);
});

scenario('a task done in Vikunja becomes a done command naming the reference, with seen, once', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41), changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  f.vk.edit(41, { done: true });
  f.poll();
  const cmds = f.queued().filter((c) => c.op !== 'set_ref');
  assert.deepEqual(cmds.map(({ batch, ...c }) => c), [{ id: '1', op: 'done', item: 'task', target: { ref: 'vk:41' }, seen: '2026-11-02T09:00:00Z' }]);
  assert.equal(row(f, key7).changed, '', 'the device stamp is unknown after our command');
  assert.equal(JSON.parse(row(f, key7).sig)[1], true);
  f.poll();
  assert.equal(f.queued().filter((c) => c.op !== 'set_ref').length, 1, 'the second poll sends nothing');
});

scenario('a change in Vikunja: title, due and priority in one change command, done in a second; seen on the first only', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41), changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  f.vk.edit(41, { title: 'Call Anna', due_date: '2026-07-01T07:30:00Z', priority: 9, done: true });
  f.poll();
  const cmds = f.queued().filter((c) => c.op !== 'set_ref').map(({ batch, id, ...c }) => c);
  assert.deepEqual(cmds, [
    { op: 'change', item: 'task', target: { ref: 'vk:41' }, seen: '2026-11-02T09:00:00Z', fields: { title: 'Call Anna', due: { date: '2026-07-01', time: '09:30' }, priority: 5 } },
    { op: 'done', item: 'task', target: { ref: 'vk:41' } },
  ]);
});

scenario('a due at noon goes back as a whole day, no due as null, and a description change alone says nothing', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41), changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  f.vk.edit(41, { due_date: '2026-12-24T11:00:00Z' });
  f.poll();
  assert.deepEqual(f.queued().at(-1).fields, { due: { date: '2026-12-24' } });
  taken(f);
  f.vk.edit(41, { due_date: NONE });
  f.poll();
  assert.deepEqual(f.queued().at(-1).fields, { due: null });
  taken(f);
  const n = f.queued().length;
  f.vk.edit(41, { description: '<p>edited in Vikunja</p>' });
  f.poll();
  assert.equal(f.queued().length, n);
});

scenario('a task with a command still waiting is left alone; once the device has taken it the next change goes without seen', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41), changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  f.vk.edit(41, { done: true });
  f.poll();
  f.vk.edit(41, { title: 'Second thought' });
  f.poll();
  assert.equal(f.queued().filter((c) => c.op !== 'set_ref').length, 1, 'the first command is still queued');
  taken(f);
  f.poll();
  const last = f.queued().at(-1);
  assert.equal(last.op, 'change');
  assert.equal(last.fields.title, 'Second thought');
  assert.equal(last.seen, undefined);
});

scenario('a device change delivered after a Vikunja change brings its stamp back and wins', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41), changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  f.vk.edit(41, { done: true });
  f.poll();
  f.call([task(7, { ref: ref(41), changed: '2026-11-02T10:00:00Z', title: 'Device wins' }, { op: 'changed' })]);
  assert.equal(f.vk.tasks.get(41).title, 'Device wins');
  assert.equal(row(f, key7).changed, '2026-11-02T10:00:00Z');
  f.vk.edit(41, { priority: 3 });
  taken(f);
  f.poll();
  assert.equal(f.queued().at(-1).seen, '2026-11-02T10:00:00Z');
});

scenario('tasks only in Vikunja and tasks outside the window are not touched', () => {
  const f = new Flow({ window: '1d' });
  const own = f.vk.add({ title: 'Mine, not the device\'s' }); // 41
  f.call([task(7)]); // 42
  f.call([task(7, { ref: ref(42), changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  f.vk.clock += 3 * DAY;
  f.vk.edit(own.id, { done: true }); // changed in the window, but not the device's
  f.vk.edit(42, { done: true }); // changed in the window
  f.vk.clock += 3 * DAY;
  f.poll(); // both are older than the window now
  assert.equal(f.queued().filter((c) => c.op !== 'set_ref').length, 0);
  f.vk.edit(own.id, { priority: 1 });
  f.poll(); // the device's task is still older than the window: its change is not read
  assert.equal(f.queued().filter((c) => c.op !== 'set_ref').length, 0);
  f.vk.edit(42, { priority: 2 });
  f.poll();
  // the whole state is compared, so the done that was out of the window comes with it
  assert.deepEqual(f.queued().filter((c) => c.op !== 'set_ref').map((c) => [c.op, c.target.ref]), [['change', 'vk:42'], ['done', 'vk:42']]);
});

scenario('a device task deleted: kept in Vikunja by default and never touched again', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41) }, { op: 'deleted' })]);
  assert.ok(f.vk.tasks.has(41));
  assert.equal(row(f, key7).state, 'gone');
  const n = f.vk.requests.length;
  f.call([task(7, { ref: ref(41), title: 'Back' }, { op: 'undone' })]);
  f.poll();
  assert.equal(f.vk.requests.slice(n).filter((r) => r.method !== 'GET').length, 0, 'only reads');
  assert.equal(f.vk.tasks.get(41).title, 'Task 7');
});

scenario('on_delete delete: the Vikunja task goes too', () => {
  const f = new Flow({ on_delete: 'delete' });
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41) }, { op: 'deleted' })]);
  assert.equal(f.vk.tasks.size, 0);
  assert.equal(row(f, key7).state, 'gone');
});

scenario('a task deleted in Vikunja: the next device event marks it gone and sends nothing more', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.vk.tasks.delete(41);
  f.call([task(7, { ref: ref(41), title: 'Changed' }, { op: 'changed' })]);
  assert.equal(row(f, key7).state, 'gone');
  const n = f.vk.requests.length;
  f.call([task(7, { ref: ref(41), title: 'Again' }, { op: 'changed' })]);
  assert.equal(f.vk.requests.slice(n).filter((r) => r.method !== 'GET').length, 0);
});

scenario('Vikunja down: no row, no command; the next event tries again', () => {
  const f = new Flow();
  f.vk.down = 502;
  f.call([task(7)]);
  assert.equal(f.tables.nota_vikunja.length, 0);
  assert.equal(f.queued().length, 0);
  f.vk.down = null;
  f.call([task(7)]);
  assert.equal(f.vk.tasks.size, 1);
  assert.equal(f.queued().length, 1);
});

scenario('a reference that is not ours, a series instance and the echo of a command are left alone', () => {
  const f = new Flow();
  f.call([task(1, { ref: 'cal:abc' }, { op: 'changed' })]);
  f.call([task(2, { series: base.data.series })]);
  f.call([task(3, {}, { source: 'outlet', command: 'b-1/0', op: 'done' })]);
  assert.equal(f.vk.requests.filter((r) => r.method !== 'GET').length, 0);
  assert.equal(f.queued().length, 0);
  const all = new Flow({ series: 'all' });
  all.call([task(2, { series: base.data.series })]);
  assert.equal(all.vk.tasks.size, 1);
});

scenario('a task linked before this workflow knew it (a reference, no row) is updated and becomes a row', () => {
  const f = new Flow();
  const t = f.vk.add({ title: 'Call Anna' });
  f.call([task(9, { ref: ref(t.id), title: 'Call Anna now', changed: '2026-11-02T09:00:00Z' }, { op: 'changed' })]);
  assert.equal(f.vk.tasks.get(t.id).title, 'Call Anna now');
  const r = row(f, '9:2026-10-14T17:48:20Z');
  assert.equal(r.state, 'linked');
  assert.equal(f.queued().length, 0);
});

scenario('a linked task whose reference was lost on the device gets its set_ref again', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41) }, { op: 'changed' })]);
  f.call([task(7, { ref: null, title: 'Restored' }, { op: 'changed' })]);
  const refs = f.queued().filter((c) => c.op === 'set_ref');
  assert.equal(refs.length, 2);
  assert.deepEqual(refs[1].target, { id: 7 });
  assert.equal(refs[1].ref, 'vk:41');
});

scenario('120 tasks done in Vikunja: batches of at most 50 commands, none lost, each task once', () => {
  const f = new Flow();
  for (let n = 1; n <= 120; n += 1) {
    const t = f.vk.add({ title: `T${n}` });
    f.tables.nota_vikunja.push({
      id: n, createdAt: n, item: `${n}:c`, task: String(n), vk: String(t.id), state: 'linked',
      changed: '2026-11-02T09:00:00Z', sig: JSON.stringify([`T${n}`, false, null, 0]), zone: 'Europe/Berlin',
    });
  }
  for (const t of f.vk.tasks.values()) f.vk.edit(t.id, { done: true });
  f.poll();
  const batches = f.tables.nota_commands.map((r) => JSON.parse(r.items));
  assert.deepEqual(batches.map((b) => b.length), [50, 50, 20]);
  assert.equal(new Set(f.queued().map((c) => c.target.ref)).size, 120);
  assert.deepEqual(batches[0].slice(0, 2).map((c) => c.id), ['1', '2']);
  assert.equal(new Set(f.tables.nota_commands.map((r) => r.batch)).size, 3);
});

scenario('the changed tasks are read over several pages', () => {
  const f = new Flow({}, new FakeVikunja({ pageSize: 2 }));
  for (let n = 1; n <= 5; n += 1) {
    const t = f.vk.add({ title: `T${n}` });
    f.tables.nota_vikunja.push({
      id: n, createdAt: n, item: `${n}:c`, task: String(n), vk: String(t.id), state: 'linked',
      changed: '', sig: JSON.stringify([`T${n}`, false, null, 0]), zone: 'UTC',
    });
  }
  for (const t of f.vk.tasks.values()) f.vk.edit(t.id, { priority: 2 });
  f.poll();
  assert.equal(f.queued().length, 5);
  assert.equal(f.vk.requests.filter((r) => r.path === '/tasks').length, 4); // 2 + 2 + 1 + empty
});

scenario('nothing changed in Vikunja: no command, no insert; an unreachable Vikunja: nothing either', () => {
  const f = new Flow();
  f.call([task(7)]);
  f.call([task(7, { ref: ref(41) }, { op: 'changed' })]);
  f.poll();
  assert.equal(f.queued().length, 1, 'only the set_ref');
  f.vk.down = 500;
  f.poll();
  assert.equal(f.queued().length, 1);
});

scenario('several new tasks in one request: one set_ref each, numbered in the batch, naming the device id', () => {
  const f = new Flow();
  f.call([task(7), task(8)]);
  const refs = f.queued();
  assert.deepEqual(refs.map((c) => [c.op, c.target.id, c.ref]), [['set_ref', 7, 'vk:41'], ['set_ref', 8, 'vk:42']]);
  assert.deepEqual(refs.map((c) => c.id), ['1', '2']);
});

if (arg('--commands')) writeFileSync(arg('--commands'), answers.map((a) => JSON.stringify(a)).join('\n') + '\n');
console.log('replayed the Vikunja workflow');
