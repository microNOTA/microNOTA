// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

// Replays the requests of docs/outlet/examples/ through tools/n8n/receiver.json without n8n
//
// This is NOT n8n. It is a small interpreter of the few node types the receiver uses (Code, If,
// Filter, Remove Duplicates, Data Table, Respond to Webhook, Execute Workflow), written from n8n's
// source (the parameter names and the behaviour of each operation are cited in receiver.md). It
// runs the receiver's own Code nodes and expressions, so a wrong connection, filter or answer shows
// here; it cannot show that n8n accepts the file or that its nodes behave the way this reads them.
//
//   node tools/n8n/replay.mjs [--workflow FILE] [--responses FILE]    exit status 0 = every scenario passed
//
// With --responses the answers are written as JSON lines {scenario, status, body}; the host test
// reads them back through the device's own answer reader.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const examples = join(here, '../../docs/outlet/examples');
const example = (name) => JSON.parse(readFileSync(join(examples, name), 'utf8'));

class Receiver {
  constructor(workflow, { enableRuns }) {
    this.wf = structuredClone(workflow);
    this.byName = new Map(this.wf.nodes.map((n) => [n.name, n]));
    if (enableRuns) {
      for (const n of this.wf.nodes) if (n.type === 'n8n-nodes-base.executeWorkflow') n.disabled = false;
    }
    this.tables = { nota_commands: [], nota_results: [] };
    this.clock = 0;
    this.seen = new Map(); // dedupe memory per node, kept across executions
  }

  insert(table, values) {
    const row = { id: this.tables[table].length + 1, createdAt: ++this.clock, ...values };
    this.tables[table].push(row);
    return row;
  }

  queue(batch, items) {
    return this.insert('nota_commands', { batch, items: JSON.stringify(items), state: 'queued' });
  }

  // One request: what the Webhook node hands on, then the graph in the order n8n's "v1" runs it
  // (a branch to its end before the next branch of the same output).
  post(body, headers = { 'x-nota-kind': body.type }) {
    this.reset();
    const start = [{ json: { headers, params: {}, query: {}, body } }];
    this.out.Webhook = start;
    this.follow('Webhook', [start]);
    return { responses: this.responses, calls: this.calls };
  }

  reset() {
    this.out = {};
    this.responses = [];
    this.calls = {};
    this.sent = [];
  }

  // A sub-flow called by the receiver: the events of one call as the items of its trigger.
  call(events, trigger = 'When Executed by Another Workflow') {
    this.reset();
    this.run(trigger, events.map((json) => ({ json })));
    return this.sent;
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
    const body = value.slice(1);
    const $ = (name) => ({
      first: () => this.out[name][0],
      all: () => this.out[name],
    });
    const calc = (code) => new Function('$json', '$', `return (${code});`)(json, $);
    const whole = body.match(/^\{\{([\s\S]*)\}\}$/);
    if (whole && !whole[1].includes('}}')) return calc(whole[1]);
    return body.replace(/\{\{([\s\S]*?)\}\}/g, (_, code) => String(calc(code)));
  }

  test(spec, json) {
    const results = spec.conditions.conditions.map((c) => {
      const left = this.expr(c.leftValue, json);
      const { type, operation } = c.operator;
      if (type === 'boolean' && operation === 'true') return left === true;
      if (type === 'string' && operation === 'equals') return String(left) === c.rightValue;
      if (type === 'string' && operation === 'notEquals') return String(left) !== c.rightValue;
      throw new Error(`replay: operator ${type}/${operation} is not interpreted`);
    });
    return spec.conditions.combinator === 'or' ? results.some(Boolean) : results.every(Boolean);
  }

  run(name, items) {
    const node = this.byName.get(name);
    const p = node.parameters;
    let outputs;
    if (node.disabled) {
      outputs = [items];
    } else {
      switch (node.type) {
        case 'n8n-nodes-base.code':
          outputs = [this.code(p.jsCode, items)];
          break;
        case 'n8n-nodes-base.if': {
          const yes = items.filter((i) => this.test(p, i.json));
          outputs = [yes, items.filter((i) => !yes.includes(i))];
          break;
        }
        case 'n8n-nodes-base.filter':
          outputs = [items.filter((i) => this.test(p, i.json))];
          break;
        case 'n8n-nodes-base.removeDuplicates':
          outputs = this.dedupe(node, items);
          break;
        case 'n8n-nodes-base.dataTable':
          outputs = [this.dataTable(node, items)];
          break;
        case 'n8n-nodes-base.respondToWebhook': {
          assert.equal(p.respondWith, 'json');
          this.responses.push({ status: p.options?.responseCode ?? 200, body: JSON.parse(this.expr(p.responseBody, items[0].json)) });
          outputs = [items];
          break;
        }
        case 'n8n-nodes-base.executeWorkflow':
          (this.calls[name] ??= []).push(items.map((i) => i.json));
          outputs = [[]];
          break;
        case 'n8n-nodes-base.executeWorkflowTrigger':
          assert.equal(p.inputSource, 'passthrough');
          outputs = [items];
          break;
        case 'n8n-nodes-base.telegram':
          // Telegram v1.2 sendMessage, as GenericFunctions.addAdditionalFields reads it: no parse mode
          // means Markdown, and the "sent automatically with n8n" line is added unless switched off.
          assert.equal(p.resource, 'message');
          assert.equal(p.operation, 'sendMessage');
          for (const i of items) {
            this.sent.push({
              chatId: this.expr(p.chatId, i.json),
              text: this.expr(p.text, i.json),
              parseMode: p.additionalFields?.parse_mode || 'Markdown',
              attribution: p.additionalFields?.appendAttribution !== false,
            });
          }
          outputs = [items];
          break;
        default:
          throw new Error(`replay: node type ${node.type} is not interpreted`);
      }
    }
    if (node.alwaysOutputData && outputs[0].length === 0) outputs[0] = [{ json: {} }];
    this.out[name] = outputs[0];
    this.follow(name, outputs);
  }

  code(js, items) {
    const input = { first: () => items[0], all: () => items };
    const $ = (name) => ({ first: () => this.out[name][0], all: () => this.out[name] });
    return new Function('$input', '$', js)(input, $);
  }

  // Remove Duplicates v2, "Remove Items Processed in Previous Executions" / "Value Is New":
  // outputs Kept and Discarded; the node refuses an input that would pass its history size.
  dedupe(node, items) {
    const p = node.parameters;
    assert.equal(p.operation, 'removeItemsSeenInPreviousExecutions');
    assert.equal(p.logic, 'removeItemsWithAlreadySeenKeyValues');
    const seen = this.seen.get(node.name) ?? new Set();
    this.seen.set(node.name, seen);
    const max = p.options?.historySize ?? 10000;
    const kept = [];
    const dropped = [];
    const inRun = new Set();
    items.forEach((item) => {
      const key = String(this.expr(p.dedupeValue, item.json));
      if (seen.has(key) || inRun.has(key)) dropped.push(item);
      else {
        inRun.add(key);
        kept.push(item);
      }
    });
    if (seen.size + inRun.size > max) throw new Error('Remove Duplicates: the number of items exceeds the history size');
    inRun.forEach((k) => seen.add(k));
    return [kept, dropped];
  }

  // Data Table v1, Row resource: get, update, insert, upsert with "All Conditions" filters.
  dataTable(node, items) {
    const p = node.parameters;
    assert.equal(p.resource, 'row');
    assert.equal(p.dataTableId.mode, 'name');
    const rows = this.tables[p.dataTableId.value];
    assert.ok(rows, `no table ${p.dataTableId.value}`);
    const todo = node.executeOnce ? items.slice(0, 1) : items;
    const out = [];
    const matches = (item) => {
      const conds = p.filters?.conditions ?? [];
      if (['update', 'upsert'].includes(p.operation)) assert.ok(conds.length > 0, 'At least one condition is required');
      assert.ok(conds.every((c) => c.condition === 'eq'));
      return rows.filter((r) => conds.every((c) => String(r[c.keyName]) === String(this.expr(c.keyValue, item.json))));
    };
    const values = (item) =>
      Object.fromEntries(Object.entries(p.columns?.value ?? {}).map(([k, v]) => [k, this.expr(v, item.json)]));
    for (const item of todo) {
      switch (p.operation) {
        case 'get': {
          let found = matches(item);
          if (p.orderBy) {
            assert.equal(p.orderByColumn, 'createdAt');
            found = [...found].sort((a, b) => (p.orderByDirection === 'ASC' ? a.createdAt - b.createdAt : b.createdAt - a.createdAt));
          }
          out.push(...(p.returnAll ? found : found.slice(0, p.limit)));
          break;
        }
        case 'update':
          matches(item).forEach((r) => {
            Object.assign(r, values(item));
            out.push(r);
          });
          break;
        case 'insert':
          out.push(this.insert(p.dataTableId.value, values(item)));
          break;
        case 'upsert': {
          const found = matches(item);
          if (found.length) found.forEach((r) => (Object.assign(r, values(item)), out.push(r)));
          else out.push(this.insert(p.dataTableId.value, values(item)));
          break;
        }
        default:
          throw new Error(`replay: Data Table ${p.operation} is not interpreted`);
      }
    }
    return out.map((r) => ({ json: { ...r } }));
  }
}

const arg = (flag) => {
  const at = process.argv.indexOf(flag);
  return at > 0 ? process.argv[at + 1] : undefined;
};
const workflow = JSON.parse(readFileSync(arg('--workflow') ?? join(here, 'receiver.json'), 'utf8'));
const log = [];
let current = '';
const answers = (r) => r.responses.map((x) => ({ scenario: current, ...x }));

function scenario(name, fn) {
  current = name;
  fn();
  console.log(`ok   ${name}`);
}

const batchOf = (r) => r.responses[0].body.commands?.batch ?? null;
const idsOf = (calls) => (calls ?? []).flat().map((e) => e.id);
const delivery = example('request.delivery.json');

scenario('an empty queue answers a pull with a plain acknowledgement', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const r = rx.post(example('request.pull.json'));
  assert.equal(r.responses.length, 1);
  assert.deepEqual(r.responses[0].body, { format: 1 });
  log.push(...answers(r));
});

scenario('a test request is acknowledged and queues nothing', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const r = rx.post(example('request.test.json'));
  assert.deepEqual(r.responses[0].body, { format: 1 });
  assert.deepEqual(Object.keys(r.calls), []);
  assert.equal(rx.tables.nota_commands.length, 0);
  log.push(...answers(r));
});

scenario('a queued batch is answered until the device reports it finished, then not again', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const batch = example('pull_answer.every-op.json').commands;
  rx.queue(batch.batch, batch.items);
  const pull = (after) => ({ ...example('request.pull.json'), pull: { after } });

  const first = rx.post(pull('b-18'));
  assert.equal(batchOf(first), batch.batch);
  assert.deepEqual(first.responses[0].body.commands.items, batch.items);
  log.push(...answers(first));

  const lost = rx.post(pull('b-18')); // the answer was lost: asked again, answered again
  assert.equal(batchOf(lost), batch.batch);

  const done = rx.post(pull(batch.batch)); // the device has it
  assert.deepEqual(done.responses[0].body, { format: 1 });
  assert.equal(rx.tables.nota_commands[0].state, 'done');
  log.push(...answers(done));

  const again = rx.post(pull(batch.batch));
  assert.deepEqual(again.responses[0].body, { format: 1 });
});

scenario('the next queued batch follows the one the device finished', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  rx.queue('b-1', [{ id: '1', op: 'done', item: 'task', target: { ref: 'vk:1' } }]);
  rx.queue('b-2', [{ id: '1', op: 'done', item: 'task', target: { ref: 'vk:2' } }]);
  const pull = (after) => ({ ...example('request.pull.json'), pull: { after } });
  assert.equal(batchOf(rx.post(pull(null))), 'b-1');
  assert.equal(batchOf(rx.post(pull('b-1'))), 'b-2');
  assert.equal(rx.post(pull('b-2')).responses[0].body.commands, undefined);
});

scenario('a request that did not ask for commands never gets any', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const batch = example('pull_answer.every-op.json').commands;
  rx.queue(batch.batch, batch.items);
  const noPull = { ...example('request.delivery-one.json'), pull: null };
  const r = rx.post(noPull);
  assert.deepEqual(r.responses[0].body, { format: 1 });
  assert.equal(rx.tables.nota_commands[0].state, 'queued');
});

scenario('a batch over 50 commands goes out as 50 and the rest waits as its own batch', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const items = Array.from({ length: 120 }, (_, i) => ({ id: String(i), op: 'done', item: 'task', target: { id: i + 1 } }));
  rx.queue('b-big', items);
  const pull = (after) => ({ ...example('request.pull.json'), pull: { after } });
  const first = rx.post(pull(null));
  assert.equal(first.responses[0].body.commands.items.length, 50);
  assert.equal(batchOf(first), 'b-big');
  log.push(...answers(first));
  const second = rx.post(pull('b-big'));
  assert.equal(batchOf(second), 'b-big+');
  assert.equal(second.responses[0].body.commands.items.length, 50);
  assert.deepEqual(second.responses[0].body.commands.items[0], items[50]);
  log.push(...answers(second));
  const third = rx.post(pull('b-big+'));
  assert.equal(batchOf(third), 'b-big++');
  assert.equal(third.responses[0].body.commands.items.length, 20);
  assert.equal(rx.post(pull('b-big++')).responses[0].body.commands, undefined);
});

scenario('a damaged queued row is answered as an empty batch so the queue moves on', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  rx.insert('nota_commands', { batch: 'b-bad', items: 'not json', state: 'queued' });
  const r = rx.post({ ...example('request.pull.json'), pull: { after: null } });
  assert.deepEqual(r.responses[0].body, { format: 1, commands: { batch: 'b-bad', items: [] } });
});

scenario('a delivery: results are recorded once, echoes are not handed on, repeats are dropped', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const sent = delivery.events.filter((e) => e.id);
  const echoes = sent.filter((e) => e.source === 'outlet');
  assert.ok(echoes.length > 0, 'the example holds an event of a command');
  const first = rx.post(delivery);
  assert.deepEqual(first.responses[0].body, { format: 1 });
  assert.equal(rx.tables.nota_results.length, 5);
  assert.deepEqual(rx.tables.nota_results.map((r) => [r.cmd, r.outcome, r.reason]).slice(2, 4), [
    ['b-18/2', 'stale', ''],
    ['b-18/3', 'refused', 'unknown'],
  ]);
  const handed = new Set(idsOf(Object.values(first.calls).flat()));
  for (const e of echoes) assert.ok(!handed.has(e.id), `echo ${e.id} was handed on`);
  // The example's only other event is a memo.recorded, which no sub-flow takes.
  assert.deepEqual(first.calls, {});
  log.push(...answers(first));

  const second = rx.post(delivery); // the answer was lost: the same request again
  assert.deepEqual(second.responses[0].body, { format: 1 });
  assert.deepEqual(second.calls, {});
  assert.equal(rx.tables.nota_results.length, 5, 'a repeated results record adds no rows');
});

scenario('each sub-flow is handed only the kinds it takes, as the events the device wrote', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const kinds = [
    ['memo.organised', 'voice', ['Run notes', 'Run messages']],
    ['memo.deleted', 'device', ['Run notes']],
    ['task.changed', 'voice', ['Run messages', 'Run vikunja']],
    ['event.changed', 'voice', ['Run messages']],
    ['memo.recorded', 'voice', []],
    ['memo.transcribed', 'voice', []],
    ['question.settled', 'voice', []],
  ];
  const events = kinds.map(([kind, source], n) => ({ id: `e0e0e0e0-${n}`, kind, format: 1, source, data: { id: n } }));
  const echo = { id: 'e0e0e0e0-99', kind: 'task.changed', format: 1, source: 'outlet', command: 'b-1/0', data: { id: 9 } };
  const r = rx.post({ ...example('request.delivery-one.json'), pull: null, events: [...events, echo] });
  assert.ok(!idsOf(Object.values(r.calls).flat()).includes(echo.id), 'the echo of a command was handed on');
  for (const [kind, , takers] of kinds) {
    const id = events.find((e) => e.kind === kind).id;
    const got = Object.entries(r.calls).filter(([, batches]) => idsOf(batches).includes(id)).map(([n]) => n).sort();
    assert.deepEqual(got, [...takers].sort(), kind);
  }
  assert.deepEqual(r.calls['Run notes'][0], events.filter((e) => ['memo.organised', 'memo.deleted'].includes(e.kind)));
});

scenario('events of one kind with different ids all arrive, a repeated id does not', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const make = (n) => ({ id: `e1e1e1e1-${n}`, kind: 'memo.organised', format: 1, source: 'voice', data: { id: n } });
  const body = (events) => ({ ...example('request.delivery-one.json'), pull: null, events });
  const first = rx.post(body([make(1), make(2)]));
  assert.deepEqual(idsOf(first.calls['Run notes']), ['e1e1e1e1-1', 'e1e1e1e1-2']);
  const second = rx.post(body([make(2), make(3)]));
  assert.deepEqual(idsOf(second.calls['Run notes']), ['e1e1e1e1-3']);
  // "Send existing data" sends the same memo again under a new id: it is not a repeat here.
  const resent = rx.post(body([{ ...make(1), id: 'e2e2e2e2-1' }]));
  assert.deepEqual(idsOf(resent.calls['Run notes']), ['e2e2e2e2-1']);
});

scenario('as shipped (the Run nodes disabled) nothing is called and the device is still answered', () => {
  const rx = new Receiver(workflow, { enableRuns: false });
  const r = rx.post(delivery);
  assert.deepEqual(r.responses[0].body, { format: 1 });
  assert.deepEqual(r.calls, {});
});

scenario('an audio request is acknowledged', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const meta = example('audio_meta.memo.json');
  const r = rx.post({ meta: JSON.stringify(meta) }, { 'x-nota-kind': 'audio' });
  assert.deepEqual(r.responses[0].body, { format: 1 });
  assert.deepEqual(r.calls, {});
});

scenario('the dedupe history refuses an input past its size, as the node does', () => {
  const rx = new Receiver(workflow, { enableRuns: true });
  const node = rx.byName.get('Drop repeated ids');
  const max = node.parameters.options.historySize;
  const set = new Set(Array.from({ length: max }, (_, i) => `x${i}`));
  rx.seen.set('Drop repeated ids', set);
  assert.throws(() => rx.post({ ...example('request.delivery-one.json'), pull: null }), /history size/);
});

// ---- the messages workflow ----

const messages = JSON.parse(readFileSync(join(here, 'messages.json'), 'utf8'));
const organised = example('event.memo-organised.json'); // source voice
const taskDone = example('event.task-changed.json'); // source outlet, op done
const eventChanged = example('event.event-changed.json'); // source page, op changed
let serial = 0;
const fresh = (e, over = {}, data = {}) => ({ ...structuredClone(e), id: `m0m0m0m0-${++serial}`, ...over, data: { ...structuredClone(e.data), ...data } });
const createdTask = (data = {}) => fresh(taskDone, { source: 'voice', op: 'created', command: undefined }, { done: false, done_at: null, created: '2026-11-02T08:00:00Z', ...data });
const createdEvent = (data = {}) => fresh(eventChanged, { source: 'voice', op: 'created' }, { created: '2026-11-02T08:05:00Z', ...data });
const tell = (rx, ...events) => rx.call(events);

// What Telegram receives in HTML parse mode: only <b>, no stray < > or &, at most 4096 characters.
function telegramReads(text) {
  const plain = text.replace(/<\/?b>/g, '');
  assert.ok(!/[<>]/.test(plain), `a raw < or > in ${JSON.stringify(text)}`);
  assert.ok(!/&(?!amp;|lt;|gt;)/.test(plain), `a raw & in ${JSON.stringify(text)}`);
  assert.equal((text.match(/<b>/g) ?? []).length, (text.match(/<\/b>/g) ?? []).length);
  const shown = plain.replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');
  assert.ok(shown.length <= 4096, `${shown.length} characters`);
}

scenario('messages: an organised memo is one message with its title and summary', () => {
  const rx = new Receiver(messages, {});
  const sent = tell(rx, organised);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].text, '<b>Memo: Plumber and invoice</b>\n• Call the plumber\n• Invoice is out');
  assert.equal(sent[0].parseMode, 'HTML');
  assert.equal(sent[0].attribution, false);
  assert.match(sent[0].chatId, /REPLACE/);
  telegramReads(sent[0].text);
});

scenario('messages: the same memo again, under any event id, is not told twice; organised again it is', () => {
  const rx = new Receiver(messages, {});
  assert.equal(tell(rx, organised).length, 1);
  assert.equal(tell(rx, organised).length, 0, 'the same event again');
  assert.equal(tell(rx, fresh(organised)).length, 0, 'the same result under a new event id');
  const again = fresh(organised, {}, { organised_at: '2026-11-02T09:00:00Z', title: 'Plumber, again' });
  assert.equal(tell(rx, again).length, 1, 'organised again, a new result');
});

scenario('messages: a task or event made by voice is one message, a change of one is none', () => {
  const rx = new Receiver(messages, {});
  const task = createdTask({ id: 11, title: 'Pay rent', description: 'before the 3rd', series: null });
  const ev = createdEvent({ id: 12, title: 'Dentist', place: 'Main Street 4', notes: 'bring the card' });
  const sent = tell(rx, task, ev);
  assert.deepEqual(sent.map((s) => s.text), [
    '<b>Task: Pay rent</b>\nDue 2026-10-23 15:00\nbefore the 3rd',
    '<b>Event: Dentist</b>\n2026-10-27 09:30\nAt Main Street 4\nbring the card',
  ]);
  sent.forEach((s) => telegramReads(s.text));
  const rx2 = new Receiver(messages, {});
  for (const op of ['changed', 'done', 'reopened', 'deleted', 'undone', 'snapshot']) {
    assert.equal(tell(rx2, fresh(createdTask({ id: 21 }), { op }), fresh(createdEvent({ id: 22 }), { op })).length, 0, op);
  }
});

scenario('messages: nothing that is not the spoken organising reaches Telegram', () => {
  const rx = new Receiver(messages, {});
  for (const source of ['device', 'page', 'outlet']) {
    assert.equal(tell(rx, fresh(organised, { source }), fresh(createdTask(), { source }), fresh(createdEvent(), { source })).length, 0, source);
  }
  // Send existing data: a memo told as the device, items as snapshots
  const existing = [fresh(organised, { source: 'device' }), fresh(createdTask(), { source: 'device', op: 'snapshot' }), fresh(createdEvent(), { source: 'device', op: 'snapshot' })];
  assert.equal(tell(rx, ...existing).length, 0);
  // kinds the workflow does not take
  assert.equal(tell(rx, fresh(organised, { kind: 'memo.transcribed' }), fresh(organised, { kind: 'memo.deleted' }), fresh(organised, { kind: 'question.settled' })).length, 0);
});

scenario('messages: a repeating task made by voice is one message for the series', () => {
  const rx = new Receiver(messages, {});
  const series = { id: 5, rule: { kind: 'weeks', n: 1, weekdays: ['mon'] } };
  const batch = [1, 2, 3].map((n) => createdTask({ id: 30 + n, title: 'Water the plants', series, due: { date: `2026-11-0${n}`, time: null, zone: 'Europe/Berlin' } }));
  const sent = tell(rx, ...batch);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].text, '<b>Task: Water the plants</b>\nDue 2026-11-01\nRepeats\nwith the PDF attached');
  assert.equal(tell(rx, createdTask({ id: 34, title: 'Water the plants', series })).length, 0);
});

scenario('messages: markup in a title is escaped, an undated event and empty fields leave no empty line', () => {
  const rx = new Receiver(messages, {});
  const sent = tell(rx,
    fresh(organised, {}, { id: 40, title: 'Tom & <Jerry>', summary: ['a < b', '1 & 2'] }),
    createdEvent({ id: 41, title: 'Call', start: null, place: '', notes: '' }),
    createdTask({ id: 42, title: 'Plain', due: null, description: '', series: null }),
    fresh(organised, {}, { id: 43, title: '', summary: [], organised_at: '2026-11-02T10:00:00Z' }));
  assert.deepEqual(sent.map((s) => s.text), [
    '<b>Memo: Tom &amp; &lt;Jerry&gt;</b>\n• a &lt; b\n• 1 &amp; 2',
    '<b>Event: Call</b>',
    '<b>Task: Plain</b>',
    '<b>Memo: memo 43</b>',
  ]);
  sent.forEach((s) => telegramReads(s.text));
});

scenario('messages: a very long summary stays within what Telegram accepts', () => {
  const rx = new Receiver(messages, {});
  const summary = Array.from({ length: 300 }, (_, i) => `${i} ${'x &<>'.repeat(30)}`);
  const sent = tell(rx, fresh(organised, {}, { id: 50, summary }), createdTask({ id: 51, description: 'é😀'.repeat(3000), series: null }));
  assert.equal(sent.length, 2);
  for (const s of sent) {
    telegramReads(s.text);
    assert.ok(s.text.endsWith('…') || s.text.endsWith('…</b>'), 'cut with an ellipsis');
  }
  assert.ok(!/[\ud800-\udbff]…/.test(sent[1].text), 'no half of a pair before the ellipsis');
});

scenario('messages: through the receiver, one message per voice item, none for a repeated delivery', () => {
  const receiver = new Receiver(workflow, { enableRuns: true });
  const flow = new Receiver(messages, {});
  const events = [
    fresh(organised, {}, { id: 60 }),
    createdTask({ id: 61, title: 'Send the invoice' }),
    createdEvent({ id: 62, title: 'Dentist' }),
    fresh(taskDone, {}), // the echo of a command
    fresh(organised, { source: 'device' }, { id: 63 }), // sent by Send existing data
    fresh(organised, { kind: 'memo.recorded' }, { id: 64 }),
  ];
  const body = { ...example('request.delivery-one.json'), pull: null, events };
  const first = receiver.post(body);
  assert.deepEqual(first.responses[0].body, { format: 1 });
  const batches = first.calls['Run messages'];
  assert.equal(batches.length, 1, 'one call per request');
  assert.equal(batches[0].length, 4, 'the voice items and the device memo, not the echo, not the recording');
  const sent = flow.call(batches[0]);
  assert.deepEqual(sent.map((s) => s.text.split('\n')[0]), ['<b>Memo: Plumber and invoice</b>', '<b>Task: Send the invoice</b>', '<b>Event: Dentist</b>']);
  const again = receiver.post(body); // the answer was lost: the same request again
  assert.equal(again.calls['Run messages'], undefined);
  assert.equal(flow.call(batches[0]).length, 0, 'and the workflow itself would not tell them twice');
});

if (arg('--responses')) {
  writeFileSync(arg('--responses'), log.map((l) => JSON.stringify(l)).join('\n') + '\n');
}
console.log(`replayed ${log.length} answers`);
