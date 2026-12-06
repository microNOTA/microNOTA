// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

// Replays the memo events of docs/outlet/examples/ through tools/n8n/notes.json without n8n
//
// This is NOT n8n. Like replay.mjs it is a small interpreter of the node types the file uses
// (Execute Workflow Trigger, Code, Filter, If, Data Table, Convert to File, Read/Write Files from
// Disk, HTTP Request), written from n8n's source (the parameter names are cited in notes.md). It runs
// the file's own Code nodes and expressions, so a wrong file name, a wrong connection or a note
// that is not what the guide says shows here. It cannot show that n8n accepts the file, that a
// WebDAV server takes the request, or that a node behaves the way this reads it. It keeps its own
// small copy of the interpreter so that the receiver's replay stays as it was.
//
//   node tools/n8n/replay_notes.mjs [--workflow FILE]    exit status 0 = every scenario passed
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const examples = join(here, '../../docs/outlet/examples');
const example = (name) => JSON.parse(readFileSync(join(examples, name), 'utf8'));
const arg = (flag) => {
  const at = process.argv.indexOf(flag);
  return at > 0 ? process.argv[at + 1] : undefined;
};
const workflow = JSON.parse(readFileSync(arg('--workflow') ?? join(here, 'notes.json'), 'utf8'));

const BASE = 'https://cloud.example.com/remote.php/dav/spaces/REPLACE-WITH-THE-SPACE-ID';
const VAULT = '/home/node/.n8n-files/vault';

class Notes {
  // `settings` overrides what the Settings node returns (what the user edits there).
  constructor(wf, settings = {}) {
    this.wf = structuredClone(wf);
    this.byName = new Map(this.wf.nodes.map((n) => [n.name, n]));
    this.settings = settings;
    this.table = []; // nota_notes
    this.clock = 0;
    this.server = new Map(); // url -> text (the WebDAV server)
    this.vault = new Map(); // path -> text (the vault folder)
    this.log = []; // 'table:upsert', 'http:PUT <url>', 'vault:write <path>' in order
    this.requests = [];
  }

  // One call of the sub-flow: the items the receiver hands over, one per event.
  call(events) {
    this.out = {};
    this.requests = [];
    const items = events.map((e) => ({ json: structuredClone(e) }));
    this.out['When called by the receiver'] = items;
    this.follow('When called by the receiver', [items]);
  }

  follow(name, outputs) {
    const conns = this.wf.connections[name]?.main ?? [];
    outputs.forEach((items, idx) => {
      if (items.length === 0) return;
      for (const c of conns[idx] ?? []) this.run(c.node, items);
    });
  }

  expr(value, json, index = 0) {
    if (typeof value !== 'string' || !value.startsWith('=')) return value;
    const $ = (name) => ({
      first: () => this.out[name][0],
      all: () => this.out[name],
      item: this.out[name][index], // paired item: the node before keeps the order and the count
    });
    const calc = (code) => new Function('$json', '$', `return (${code});`)(json, $);
    const body = value.slice(1);
    const whole = body.match(/^\{\{([\s\S]*)\}\}$/);
    if (whole && !whole[1].includes('}}')) return calc(whole[1]);
    return body.replace(/\{\{([\s\S]*?)\}\}/g, (_, code) => String(calc(code)));
  }

  test(spec, json, index) {
    const results = spec.conditions.conditions.map((c) => {
      const left = this.expr(c.leftValue, json, index);
      const { type, operation } = c.operator;
      if (type === 'string' && operation === 'equals') return String(left) === c.rightValue;
      throw new Error(`replay: operator ${type}/${operation} is not interpreted`);
    });
    return spec.conditions.combinator === 'or' ? results.some(Boolean) : results.every(Boolean);
  }

  run(name, items) {
    const node = this.byName.get(name);
    const p = node.parameters;
    let outputs;
    switch (node.type) {
      case 'n8n-nodes-base.code': {
        assert.equal(p.mode, 'runOnceForAllItems');
        const $ = (n) => ({ first: () => this.out[n][0], all: () => this.out[n] });
        outputs = [new Function('$input', '$', p.jsCode)({ first: () => items[0], all: () => items }, $)];
        if (name === 'Settings') outputs[0][0].json = { ...outputs[0][0].json, ...this.settings };
        break;
      }
      case 'n8n-nodes-base.filter':
        outputs = [items.filter((i, k) => this.test(p, i.json, k))];
        break;
      case 'n8n-nodes-base.if': {
        const yes = items.filter((i, k) => this.test(p, i.json, k));
        outputs = [yes, items.filter((i) => !yes.includes(i))];
        break;
      }
      case 'n8n-nodes-base.dataTable':
        outputs = [this.dataTable(node, items)];
        break;
      case 'n8n-nodes-base.convertToFile':
        assert.equal(p.operation, 'toText');
        outputs = [items.map((i) => {
          const text = i.json[p.sourceProperty];
          assert.equal(typeof text, 'string', 'the text to write');
          return { json: {}, binary: { [p.binaryPropertyName]: { text } } };
        })];
        break;
      case 'n8n-nodes-base.readWriteFile':
        assert.equal(p.operation, 'write');
        outputs = [items.map((i, k) => {
          const path = this.expr(p.fileName, i.json, k);
          assert.ok(i.binary?.[p.dataPropertyName], 'the file to write is in the binary field');
          this.vault.set(path, i.binary[p.dataPropertyName].text);
          this.log.push(`vault:write ${path}`);
          return { json: {} };
        })];
        break;
      case 'n8n-nodes-base.httpRequest':
        outputs = [items.map((i, k) => this.http(node, i, k))];
        break;
      default:
        throw new Error(`replay: node type ${node.type} is not interpreted`);
    }
    this.out[name] = outputs[0];
    this.follow(name, outputs);
  }

  http(node, item, index) {
    const p = node.parameters;
    assert.equal(p.authentication, 'genericCredentialType');
    assert.equal(p.genericAuthType, 'httpBasicAuth');
    assert.ok(node.credentials.httpBasicAuth, 'a credential, by name');
    const url = this.expr(p.url, item.json, index);
    const req = { method: p.method, url };
    if (p.sendBody) {
      assert.equal(p.contentType, 'raw');
      req.contentType = p.rawContentType;
      req.body = this.expr(p.body, item.json, index);
    }
    this.requests.push(req);
    this.log.push(`http:${req.method} ${url}`);
    if (req.method === 'PUT') this.server.set(url, req.body);
    else if (req.method === 'DELETE') this.server.delete(url);
    else throw new Error(`replay: HTTP ${req.method} is not interpreted`);
    return { json: {} };
  }

  dataTable(node, items) {
    const p = node.parameters;
    assert.equal(p.resource, 'row');
    assert.equal(p.dataTableId.value, 'nota_notes');
    const out = [];
    const todo = node.executeOnce ? items.slice(0, 1) : items;
    for (const [k, item] of todo.entries()) {
      if (p.operation === 'get') {
        assert.equal(p.returnAll, true);
        out.push(...this.table);
      } else if (p.operation === 'upsert') {
        const conds = p.filters.conditions;
        assert.ok(conds.length > 0);
        const found = this.table.filter((r) => conds.every((c) => String(r[c.keyName]) === String(this.expr(c.keyValue, item.json, k))));
        const values = Object.fromEntries(Object.entries(p.columns.value).map(([c, v]) => [c, this.expr(v, item.json, k)]));
        for (const v of Object.values(values)) assert.equal(typeof v, 'string', 'every column is a string');
        if (found.length) found.forEach((r) => (Object.assign(r, values), out.push(r)));
        else {
          const row = { id: this.table.length + 1, createdAt: ++this.clock, ...values };
          this.table.push(row);
          out.push(row);
        }
        this.log.push('table:upsert');
      } else throw new Error(`replay: Data Table ${p.operation} is not interpreted`);
    }
    const shown = out.map((r) => ({ json: { ...r } }));
    if (node.alwaysOutputData && shown.length === 0) shown.push({ json: {} });
    return shown;
  }
}

// The front matter of a note, read back: JSON strings, `key: []`, lists and bare values.
function front(text) {
  assert.ok(text.startsWith('---\n'), 'starts with a front matter');
  const end = text.indexOf('\n---\n', 4);
  assert.ok(end > 0, 'the front matter ends');
  const got = {};
  let list = null;
  for (const line of text.slice(4, end).split('\n')) {
    let m;
    if ((m = line.match(/^  - (".*")$/))) list.push(JSON.parse(m[1]));
    else if ((m = line.match(/^([a-z_]+):$/))) got[m[1]] = list = [];
    else if ((m = line.match(/^([a-z_]+): \[\]$/))) got[m[1]] = [];
    else if ((m = line.match(/^([a-z_]+): (.*)$/))) got[m[1]] = m[2].startsWith('"') ? JSON.parse(m[2]) : m[2];
    else assert.fail(`a line that is not YAML of ours: ${line}`);
  }
  return { head: got, body: text.slice(end + 5) };
}

const organised = example('event.memo-organised.json');
const deleted = (id, extra = {}) => ({ ...example('event.memo-deleted.json'), id: `d-${id}`, data: { ...example('event.memo-deleted.json').data, id }, ...extra });
const memo = (id, data = {}, extra = {}) => ({
  ...organised,
  id: `o-${id}-${Math.random().toString(16).slice(2)}`,
  data: { ...organised.data, id, file: `R${String(id).padStart(7, '0')}`, ...data },
  ...extra,
});
const note7 = `${BASE}/microNOTA/Notes/0007.md`;
const project = (slug) => `${BASE}/microNOTA/Projects/${slug}.md`;

function scenario(name, fn) {
  fn();
  console.log(`ok   ${name}`);
}

scenario('an organised memo: its note, its project file and its row, with the WebDAV credential', () => {
  const rx = new Notes(workflow);
  rx.call([organised]);
  assert.deepEqual(rx.requests.map((r) => [r.method, r.url]), [['PUT', note7], ['PUT', project('home-garden')]]);
  for (const r of rx.requests) assert.equal(r.contentType, 'text/markdown; charset=utf-8');
  const { head, body } = front(rx.server.get(note7));
  assert.deepEqual(head, {
    title: 'Plumber and invoice',
    aliases: ['Plumber and invoice'],
    date: '2026-10-14',
    recorded: '2026-10-14 19:46:40', // 17:46:40Z in Europe/Berlin (summer time)
    tags: ['calls'],
    projects: ['Home & Garden'],
    people: ['Ana'],
    memo: '7',
    file: 'R0000007',
    device: 'nota-1a2b',
    length_s: '95',
    model: 'test-model',
    organised: '2026-10-14T17:51:40Z',
  });
  assert.equal(
    body,
    '\n# Plumber and invoice\n\n## Summary\n\n- Call the plumber\n- Invoice is out\n\n## Transcript\n\n' +
      'Call the plumber about the leak on Thursday, and remind me to send the invoice on Friday.\n',
  );
  const proj = rx.server.get(project('home-garden'));
  assert.deepEqual(front(proj).head, { project: 'Home & Garden', memos: '1' });
  assert.ok(proj.includes('## 2026-10-14 \u00b7 Plumber and invoice\n\n- Call the plumber\n- Invoice is out\n\n[Open the note](../Notes/0007.md)'));
  assert.equal(rx.table.length, 1);
  assert.equal(rx.table[0].state, 'kept');
  assert.equal(rx.table[0].memo, '7');
  assert.equal(rx.vault.size, 0);
});

scenario('the row is saved before any file is written', () => {
  const rx = new Notes(workflow);
  rx.call([organised]);
  assert.equal(rx.log[0], 'table:upsert');
  assert.ok(rx.log.slice(1).every((l) => l.startsWith('http:')));
});

scenario('the same memo sent again under a new event id rewrites the same files, adds no row', () => {
  const rx = new Notes(workflow);
  rx.call([organised]);
  const first = [...rx.server.entries()];
  rx.call([{ ...organised, id: 'resent-1' }]);
  assert.deepEqual([...rx.server.entries()], first);
  assert.equal(rx.table.length, 1);
  assert.equal(rx.requests.length, 2);
});

scenario('an Obsidian vault: the files are written to the folder, nothing goes to a server', () => {
  const rx = new Notes(workflow, { target: 'obsidian' });
  rx.call([organised]);
  assert.deepEqual([...rx.vault.keys()], [`${VAULT}/microNOTA/Notes/0007.md`, `${VAULT}/microNOTA/Projects/home-garden.md`]);
  assert.equal(rx.requests.length, 0);
  assert.equal(front(rx.vault.get(`${VAULT}/microNOTA/Notes/0007.md`)).head.title, 'Plumber and invoice');
});

scenario('a deleted memo is marked by default: the note stays, the project file loses it', () => {
  const rx = new Notes(workflow);
  rx.call([organised]);
  rx.requests = [];
  rx.call([deleted(7)]);
  assert.deepEqual(rx.requests.map((r) => [r.method, r.url]), [['PUT', note7], ['PUT', project('home-garden')]]);
  const { head, body } = front(rx.server.get(note7));
  assert.equal(head.deleted, '2026-11-01');
  assert.equal(head.title, 'Plumber and invoice');
  assert.ok(body.startsWith('\n> Deleted on the device on 2026-11-01. This note is what was kept.\n'));
  assert.ok(body.includes('Call the plumber about the leak'));
  assert.deepEqual(front(rx.server.get(project('home-garden'))).head, { project: 'Home & Garden', memos: '0' });
  assert.ok(rx.server.get(project('home-garden')).includes('_No notes at the moment._'));
  assert.equal(rx.table[0].state, 'deleted');
  rx.requests = [];
  rx.call([deleted(7, { id: 'again' })]); // a second delete changes nothing
  assert.equal(rx.requests.length, 0);
});

scenario('with on_delete delete the WebDAV note is removed and its text is not kept', () => {
  const rx = new Notes(workflow, { on_delete: 'delete' });
  rx.call([organised]);
  rx.requests = [];
  rx.call([deleted(7)]);
  assert.deepEqual(rx.requests.map((r) => [r.method, r.url]), [['DELETE', note7], ['PUT', project('home-garden')]]);
  assert.ok(!rx.server.has(note7));
  assert.equal(rx.table[0].state, 'deleted');
  assert.equal(rx.table[0].note, '');
});

scenario('an Obsidian vault never deletes: on_delete delete is a mark there', () => {
  const rx = new Notes(workflow, { target: 'obsidian', on_delete: 'delete' });
  rx.call([organised]);
  rx.call([deleted(7)]);
  const written = rx.vault.get(`${VAULT}/microNOTA/Notes/0007.md`);
  assert.equal(front(written).head.deleted, '2026-11-01');
  assert.ok(rx.table[0].note.includes('Call the plumber'));
  assert.equal(rx.requests.length, 0);
});

scenario('a deleted memo the notes never had (the example) does nothing', () => {
  const rx = new Notes(workflow);
  rx.call([example('event.memo-deleted.json')]);
  assert.equal(rx.requests.length, 0);
  assert.equal(rx.table.length, 0);
  assert.equal(rx.log.length, 0);
});

scenario('an organised memo and its delete in one call end deleted, one write of the note', () => {
  const rx = new Notes(workflow);
  rx.call([organised, deleted(7)]);
  assert.equal(rx.table.length, 1);
  assert.equal(rx.table[0].state, 'deleted');
  assert.deepEqual(rx.requests.map((r) => r.url), [note7, project('home-garden')]);
  assert.equal(front(rx.server.get(note7)).head.deleted, '2026-11-01');
});

scenario('a memo moved to another project leaves the old project file without it', () => {
  const rx = new Notes(workflow);
  rx.call([organised]);
  rx.requests = [];
  rx.call([memo(7, { projects: ['Work'] })]);
  assert.deepEqual(rx.requests.map((r) => r.url), [note7, project('home-garden'), project('work')]);
  assert.equal(front(rx.server.get(project('home-garden'))).head.memos, '0');
  assert.equal(front(rx.server.get(project('work'))).head.memos, '1');
  assert.equal(rx.table.length, 1);
});

scenario('a project file lists its memos newest first, in a memo with several projects too', () => {
  const rx = new Notes(workflow);
  rx.call([
    memo(3, { title: 'Older', started: '2026-10-01T08:00:00Z', projects: ['Home & Garden', 'Work'] }),
    memo(9, { title: 'Newer', started: '2026-10-20T08:00:00Z' }),
  ]);
  const home = rx.server.get(project('home-garden'));
  assert.equal(front(home).head.memos, '2');
  assert.ok(home.indexOf('Newer') < home.indexOf('Older'));
  assert.equal(front(rx.server.get(project('work'))).head.memos, '1');
});

scenario('a transcript that is absent or cut is said so in the note', () => {
  const rx = new Notes(workflow);
  rx.call([memo(7, { text: undefined })]);
  assert.ok(rx.server.get(note7).includes('_The transcript is not in this note: the device did not send it (89 bytes on the device)._'));
  assert.ok(!rx.server.get(note7).includes('Call the plumber about the leak'));
  rx.call([memo(7, { text: 'Call the plum', text_len: 89, text_cut: true })]);
  assert.ok(rx.server.get(note7).includes('Call the plum\n\n_Cut: the device sent the first part of 89 bytes._\n'));
});

scenario('awkward words stay valid YAML and ASCII file names', () => {
  const rx = new Notes(workflow);
  rx.call([memo(7, {
    title: 'He said "hi"\\ and left: #1',
    tags: ['to do', '2026', 'a#b', ''],
    people: [],
    projects: ['B\u00fcro', '\u65e5\u672c\u8a9e', 'Home & Garden'],
    length_s: null,
  })]);
  const { head } = front(rx.server.get(note7));
  assert.equal(head.title, 'He said "hi"\\ and left: #1');
  assert.deepEqual(head.tags, ['to-do', 'tag-2026', 'ab']);
  assert.deepEqual(head.people, []);
  assert.equal(head.length_s, undefined);
  assert.deepEqual(head.projects, ['B\u00fcro', '\u65e5\u672c\u8a9e', 'Home & Garden']);
  const names = rx.requests.map((r) => r.url.slice(BASE.length + 1));
  assert.ok(names.includes('microNOTA/Projects/buro.md'));
  assert.ok(names.includes('microNOTA/Projects/home-garden.md'));
  const odd = names.filter((n) => n.startsWith('microNOTA/Projects/p-'));
  assert.equal(odd.length, 1);
  for (const n of names) assert.match(n, /^[A-Za-z0-9/._-]+$/);
});

scenario('a number over four digits and a folder with a space', () => {
  const rx = new Notes(workflow, { folder: '/my notes/' });
  rx.call([memo(12345)]);
  assert.ok(rx.server.has(`${BASE}/my%20notes/Notes/12345.md`));
  const small = new Notes(workflow);
  small.call([memo(42)]);
  assert.ok(small.server.has(`${BASE}/microNOTA/Notes/0042.md`));
});

scenario('events that are not a memo with a number are left alone', () => {
  const rx = new Notes(workflow);
  rx.call([{ id: 'x', kind: 'memo.organised', data: {} }, { id: 'y', kind: 'task.changed', data: { id: 4 } }]);
  assert.equal(rx.log.length, 0);
});

console.log('replayed the notes workflow');
