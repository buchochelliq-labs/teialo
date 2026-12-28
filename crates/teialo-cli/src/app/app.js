'use strict';
// The page asks the server what there is and builds itself from the answer.
// Text from the graph is only ever set as text, never as markup.

const REST = '*';
const SHOWN = 50;
const $ = (id) => document.getElementById(id);

// The key arrives in the address and is then kept for this tab only.
const given = new URLSearchParams(location.hash.slice(1)).get('key');
if (given) {
  sessionStorage.setItem('key', given);
  history.replaceState(null, '', location.pathname + '#/');
}

let home = null;

async function api(path, body) {
  let response;
  try {
    response = await fetch('api/' + path, {
      method: body === undefined ? 'GET' : 'POST',
      headers: { 'x-teialo-key': sessionStorage.getItem('key') || '', 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new Error('Teialo has stopped. Run “teialo app” again and open the new address.');
  }
  const answer = await response.json().catch(() => ({ error: 'Teialo could not read that request.' }));
  if (!response.ok) throw new Error(answer.error);
  return answer;
}

/** An element: h('p', { class: 'soft' }, 'text', child). Nothing is parsed as HTML. */
function h(tag, props, ...children) {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(props || {})) {
    if (value === undefined || value === null || value === false) continue;
    if (name.startsWith('on')) el.addEventListener(name.slice(2), value);
    else if (name === 'value') el.value = value;
    else if (name === 'checked') el.checked = value;
    else el.setAttribute(name, value === true ? '' : value);
  }
  el.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false && c !== ''));
  return el;
}

function say(text, bad) {
  $('say').textContent = text || '';
  $('say').className = bad ? 'bad' : '';
}

/** A button's work: one press at a time, and what went wrong is said. */
const act = (work) => async (event) => {
  const button = event.currentTarget;
  button.disabled = true;
  try {
    await work();
  } catch (error) {
    say(error.message, true);
  } finally {
    button.disabled = false;
  }
};

let names = 0;
function field(label, input, wide) {
  input.id = 'f' + ++names;
  return h('div', { class: wide ? 'field two' : 'field' }, h('label', { for: input.id }, label), input);
}

// ---- Links between glossaries ----

const called = (t) => t.label || t.id;
const home_of = (t) => (t.missing ? 'No source here describes it any more' : 'From ' + (t.glossaries.length ? t.glossaries : t.sources).join(', '));
/** What a link says of `b`, seen from `a`. Two terms can have one name. */
const compared = (kind, a, b) => {
  const [x, y] = called(a) === called(b) ? ['The first', 'the second'] : [`“${called(a)}”`, `“${called(b)}”`];
  return {
    same: called(a) === called(b) ? 'They mean exactly the same' : `${x} and ${y} mean exactly the same`,
    close: 'They are close, and not the same',
    broader: `${start(y)} is broader`,
    narrower: `${start(y)} is narrower`,
    related: 'They are related in some other way',
  }[kind];
};
const linkWords = { same: 'Same as', close: 'Close to', broader: 'Broader term', narrower: 'Narrower term', related: 'Related term' };
const linkedBy = (s) => [s.by, 'in ' + s.source].filter(Boolean).join(', ') + (s.why ? `: ${s.why}` : '') + (s.confidence === null ? '' : ` (confidence ${s.confidence})`);
const marks = (broken, confirmed) => [broken && h('span', { class: 'chip bad' }, 'Broken link'), !confirmed && h('span', { class: 'chip' }, 'Nobody has confirmed it')];
const orders = (on) => on && h('p', { class: 'warn' }, 'This text gives orders to an AI assistant. Treat it with care.');
/** One term as its own sources describe it. */
const termCard = (t) => h('div', { class: 'card term' }, h('h3', {}, thingLink(t.id, called(t))), h('p', { class: t.missing ? 'warn' : 'soft' }, home_of(t)),
  t.definition ? h('p', {}, t.definition) : h('p', { class: 'soft' }, 'No definition'), orders(t.instructions),
  t.aliases.length > 0 && h('p', { class: 'soft' }, 'Also called ' + t.aliases.join(', ')), h('p', { class: 'soft id' }, t.id));

const thingLink = (id, text) => h('a', { href: '#/thing/' + encodeURIComponent(id) }, text);
const plural = (n, one, many) => n.toLocaleString() + ' ' + (n === 1 ? one : many || one + 's');
const typeLabel = (id) => (home.types.find((t) => t.id === id) || { label: id }).label;
const predicateLabel = (id) => (home.predicates.find((p) => p.id === id) || { label: id.replace(/^onto:/, '').replaceAll('_', ' ') }).label;
const head = (title, lead, ...right) => h('div', { class: 'head' }, h('div', {}, h('h1', {}, title), lead && h('p', { class: 'soft' }, lead)), h('div', { class: 'row' }, right));
const start = (text) => text.charAt(0).toUpperCase() + text.slice(1);

// ---- Explore ----

/** A long list shows its start and offers the rest. */
function some(items, make, wrap) {
  const body = wrap(items.slice(0, SHOWN).map(make));
  if (items.length <= SHOWN) return body;
  const more = h('button', { onclick: () => { const all = wrap(items.map(make)); body.replaceWith(all); more.remove(); } }, 'Show all ' + items.length.toLocaleString());
  return [body, h('div', {}, more)];
}

function explore() {
  const results = h('div', { class: 'groups' });
  const byKind = () => home.types.map((t) => [t.label, home.things.filter((x) => (t.id ? x.types.includes(t.id) : !x.types.length))]);
  // Two glossaries can each have a Revenue: the id tells them apart.
  const named = home.things.reduce((n, x) => n.set(x.label, (n.get(x.label) || 0) + 1), new Map());
  const row = (x) => h('tr', {}, h('th', { scope: 'row', class: 'what' }, thingLink(x.id, x.label)), h('td', {}, x.about, (!x.about || named.get(x.label) > 1) && h('div', { class: 'soft' }, x.id)), h('td', { class: 'end' }, x.disputed && h('span', { class: 'chip bad' }, 'Disagreement')));
  const show = (groups) => results.replaceChildren(...groups.filter(([, things]) => things.length).map(([title, things]) => h('section', {}, h('h2', {}, `${title} (${things.length.toLocaleString()})`), some(things, row, (rows) => h('div', { class: 'wide' }, h('table', {}, h('tbody', {}, rows)))))));
  let asked = 0;
  const search = h('input', { type: 'search', placeholder: 'A name, or a word from a definition', oninput: async () => {
    const q = search.value.trim(), turn = ++asked;
    if (!q) return show(byKind());
    try {
      const ids = await api('search?q=' + encodeURIComponent(q));
      if (turn !== asked) return;
      const found = ids.map((id) => home.things.find((x) => x.id === id)).filter(Boolean);
      show([['Found', found]]);
      if (!found.length) results.replaceChildren(h('p', {}, 'Nothing matches. Try another word.'));
    } catch (error) { say(error.message, true); }
  } });
  results.style.cssText = 'display:flex;flex-direction:column;gap:32px';
  if (home.things.length) show(byKind());
  else results.replaceChildren(h('p', {}, 'There is nothing here yet. ', h('a', { href: '#/add' }, 'Add your first facts'), ', or sync your sources.'));
  return [head('Explore', plural(home.things.length, 'thing') + ' of ' + plural(home.types.length, 'kind')), field('Search', search), results];
}

// ---- One thing ----

const standard = () => ({ sections: [{ title: 'Facts', show: [REST], as: 'table' }], sources: true, authority: true });
const STATES = { disputed: ['Disagreement', 'bad'], chosen: ['Used: its source has priority', ''], not_chosen: ['Not used', 'bad'], proposed: ['Waiting for review', ''] };
const SURE = { reviewed: 'Reviewed', declared: 'Declared', observed: 'Observed', inferred: 'A guess', proposed: 'Proposed' };

/** The strongest source's word for how sure a fact is. */
function sure(fact) {
  // Another team's review is theirs, not ours.
  const ours = fact.sources.filter((s) => !s.borrowed), from = ours.length ? ours : fact.sources;
  const best = ['reviewed', 'declared', 'observed', 'inferred', 'proposed'].find((a) => from.some((s) => s.authority === a));
  if (!ours.length) return h('span', { class: 'chip' }, `${SURE[best] || best} by ${[...new Set(from.filter((s) => s.authority === best).map((s) => s.by || s.source))].join(', ')}`);
  return h('span', { class: best === 'reviewed' || best === 'declared' ? 'chip good' : 'chip' }, SURE[best] || best);
}

const said = (fact) => h('span', { title: fact.sources.map((s) => s.at).filter(Boolean).join('\n') }, [...new Set(fact.sources.map((s) => (s.by ? `${s.by} (${s.source})` : s.source)))].join(', '));

function value(fact) {
  const more = Object.entries({ ...fact.qualifiers, ...fact.valid }).map(([k, v]) => k.replaceAll('_', ' ') + ': ' + (typeof v === 'string' ? v : JSON.stringify(v))).join(', ');
  return [fact.entity ? thingLink(fact.entity, fact.text) : fact.text, more && h('span', { class: 'soft' }, ` (${more})`), fact.instructions && h('div', { class: 'warn' }, 'This text gives orders to an AI assistant. Treat it with care.')];
}

/** What the teams say of a fact, and what this team can say of it. */
function feedback(f) {
  return (f.feedback || []).flatMap((x) => {
    const teams = x.teams || [];
    const checked = teams.filter((t) => t.checked).map((t) => t.team);
    const objections = teams.filter((t) => t.challenge);
    const body = { source: x.source, claim: x.claim };
    const judge = (verdict, done) => act(async () => { await api('judge', { ...body, verdict: typeof verdict === 'function' ? verdict() : verdict }); await refresh(done); });
    const reason = h('input', { maxlength: 300, autocomplete: 'off' });
    const problem = h('select', {}, h('option', { value: 'wrong' }, 'It is wrong'), h('option', { value: 'out_of_date' }, 'It is out of date'));
    const rate = (helped) => act(async () => { await api('rate', { ...body, helped }); await refresh('Noted. It stays on this machine until you share it from Teams.'); });
    const about = (text) => `${text}: ${f.label || 'definition'}`;
    return [
      checked.length > 0 && h('div', {}, h('span', { class: 'chip good' }, 'Checked by ' + checked.join(', '))),
      objections.map((t) => h('div', { class: 'warn' }, `${t.team} says this is ${t.challenge.problem === 'wrong' ? 'wrong' : 'out of date'}: “${t.challenge.reason}”`, t.kept && h('div', {}, `Kept by its team: “${t.kept.reason}”`))),
      !x.own && home.teams && h('details', { class: 'say' }, h('summary', { 'aria-label': about('Give feedback on') }, 'Give feedback'),
        h('div', { class: 'row' }, h('button', { class: 'small', onclick: rate(true) }, 'It helped'), h('button', { class: 'small', onclick: rate(false) }, 'It did not help'),
          h('button', { class: 'small', onclick: judge('checked', 'Your team has checked this fact. The other teams see it after their next sync.') }, 'My team checked it'),
          teams.some((t) => t.team === home.teams && (t.checked || t.challenge)) && h('button', { class: 'small', onclick: judge('withdrawn', 'Taken back.') }, 'Take back what my team said')),
        h('div', { class: 'row' }, field('What is wrong', problem), field('Why (other teams see this; leave out names)', reason, true),
          h('button', { onclick: judge(() => ({ challenged: { problem: problem.value, reason: reason.value } }), 'Challenged. Its team gets your reason after their next sync.') }, 'Challenge it'))),
      x.own && objections.some((t) => !t.kept) && h('details', { class: 'say' }, h('summary', { 'aria-label': about('Answer the challenge to') }, 'Answer'),
        h('p', { class: 'soft' }, 'To correct it, change the fact and share it again from Teams. To keep it, say why.'),
        h('div', { class: 'row' }, field('Why it stays (other teams see this; leave out names)', reason, true), h('button', { onclick: judge(() => ({ kept: { reason: reason.value } }), 'Kept. Both reasons are shown to everyone.') }, 'Keep it as it is'))),
    ];
  });
}

const state = (fact) => STATES[fact.state] && h('span', { class: 'chip ' + STATES[fact.state][1] }, STATES[fact.state][0]);

async function thingPage(id) {
  const x = await api('thing?id=' + encodeURIComponent(id));
  const kind = x.types[0] || '';
  const saved = home.layouts[kind];
  let layout = saved || standard();
  let editing = false;

  // The name, kinds and other names are in the heading; a disputed one is a fact to settle.
  const heading = (p) => ['onto:label', 'onto:type'].includes(p.predicate) && p.facts.every((f) => f.state === 'agreed');
  const get = (predicate) => x.properties.find((p) => p.predicate === predicate);
  const definition = get('onto:definition');
  const lead = definition && definition.facts.length === 1 && definition.facts[0].state === 'agreed' ? definition.facts[0] : null;
  const facts = x.properties.filter((p) => !heading(p) && !(lead && p === definition)).flatMap((p) => p.facts.map((f) => ({ ...f, predicate: p.predicate, label: start(p.label) })));

  const undo = (f, predicate) => f.removable && h('button', { class: 'small', 'aria-label': 'Remove: ' + f.text, onclick: act(async () => {
    if (!confirm(`Remove “${f.text}”?`)) return;
    await api('remove', { subject: x.id, predicate, object: f.object });
    await refresh('Removed.');
  }) }, 'Remove');

  const draw = {
    table: (rows, l) => some(rows, (f) => h('tr', {}, h('th', { scope: 'row', class: 'what' }, f.label), h('td', {}, value(f), ' ', state(f), feedback(f)), l.sources && h('td', {}, said(f)), l.authority && h('td', {}, sure(f)), h('td', { class: 'end' }, undo(f, f.predicate))),
      (body) => h('div', { class: 'wide' }, h('table', {}, h('thead', {}, h('tr', {}, h('th', { scope: 'col' }, 'What it says'), h('th', { scope: 'col' }, 'Value'), l.sources && h('th', { scope: 'col' }, 'Who says so'), l.authority && h('th', { scope: 'col' }, 'How sure'), h('td', {}))), h('tbody', {}, body)))),
    cards: (rows, l) => some(rows, (f) => h('div', { class: 'card' }, h('span', { class: 'soft' }, f.label), h('span', { class: 'value' }, value(f)), state(f), feedback(f), l.sources && h('span', { class: 'soft' }, said(f)), l.authority && sure(f), undo(f, f.predicate)), (cards) => h('div', { class: 'cards' }, cards)),
    list: (rows, l) => some(rows, (f) => h('li', { class: 'row' }, h('span', { class: 'soft' }, f.label), h('span', {}, value(f)), state(f), l.sources && h('span', { class: 'soft' }, said(f)), l.authority && sure(f), undo(f, f.predicate), feedback(f)), (items) => h('ul', { class: 'list' }, items)),
  };

  // A word that teams count differently: every meaning, and this team's choice.
  const choose = (meaning, done) => act(async () => { await api('meaning', { word: x.id, meaning }); await refresh(done + ' Commit the pack to share it.'); });
  const word = x.word && h('section', { class: 'panel' },
    h('h2', {}, 'What this means'),
    h('p', {}, { team: 'Teams use this word for different things. Your team has chosen one, and agents use it.', shared: 'Teams use this word for different things. Your team has not chosen, so agents use the shared default.', nobody: 'Teams use this word for different things, and nobody has chosen one for your team. Agents will ask which one you mean.' }[x.word.by]),
    h('ul', { class: 'list' }, x.word.options.map((m) => h('li', { class: 'meaning' },
      h('div', { class: 'row' }, thingLink(m.id, m.label), m.id === x.word.chosen && h('span', { class: 'chip good' }, x.word.by === 'team' ? 'Your team uses this' : 'Shared default'),
        home.writes_to && !(m.id === x.word.chosen && x.word.by === 'team') && h('button', { class: 'small', 'aria-label': 'Use this meaning: ' + m.label, onclick: choose(m.id, `Your team now uses “${m.label}”.`) }, 'Use this one')),
      m.about && h('p', {}, m.about), m.instructions && h('p', { class: 'warn' }, 'This text gives orders to an AI assistant. Treat it with care.'),
      m.counted_by.length > 0 && h('p', { class: 'soft' }, 'Counted by ', m.counted_by.flatMap((c, i) => [i ? ', ' : '', thingLink(c.id, c.label)]))))),
    home.writes_to && x.word.by === 'team' && h('div', {}, h('button', { onclick: choose(null, 'Your team’s choice is removed.') }, 'Remove your team’s choice')));

  const body = h('div', {});
  body.style.cssText = 'display:flex;flex-direction:column;gap:32px';
  const editor = h('div', {});

  function drawBody() {
    const named = new Set(layout.sections.flatMap((s) => s.show));
    const sections = layout.sections.map((s) => [s, facts.filter((f) => s.show.includes(f.predicate) || (s.show.includes(REST) && !named.has(f.predicate)))]);
    const left = named.has(REST) ? 0 : facts.filter((f) => !named.has(f.predicate)).length;
    body.replaceChildren(
      ...sections.filter(([, rows]) => rows.length || editing).map(([s, rows]) => h('section', {}, h('h2', {}, s.title || 'Untitled'), rows.length ? draw[s.as || 'table'](rows, layout) : h('p', { class: 'soft' }, 'Nothing to show here for this one.'))),
      ...(left ? [h('div', { class: 'row' }, plural(left, 'more fact is', 'more facts are') + ' not in this layout.', h('button', { onclick: () => { layout = { ...layout, sections: [...layout.sections, { title: 'Everything else', show: [REST], as: 'table' }] }; drawAll(); } }, 'Show ' + (left === 1 ? 'it' : 'them')))] : []),
      ...(!facts.length && !lead ? [h('p', {}, 'Nothing is said about this yet.')] : []),
      ...(x.links.length ? [h('section', {}, h('h2', {}, 'What links here'), some(x.links, (e) => h('li', {}, thingLink(e.id, e.label), h('span', { class: 'soft' }, ' ' + e.predicate + ' this')), (items) => h('ul', { class: 'list' }, items)))] : []),
    );
  }

  function drawEditor() {
    if (!editing) return editor.replaceChildren();
    // What is said about this kind of thing, and anything the layout already names.
    const known = [...new Set([...(home.types.find((t) => t.id === kind) || { predicates: [] }).predicates, ...facts.map((f) => f.predicate), ...layout.sections.flatMap((s) => s.show)])].filter((p) => p !== REST).sort((a, b) => predicateLabel(a).localeCompare(predicateLabel(b)));
    const change = (i, part) => { layout = { ...layout, sections: layout.sections.map((s, k) => (k === i ? { ...s, ...part } : s)) }; };
    const move = (i, by) => { const s = [...layout.sections]; [s[i], s[i + by]] = [s[i + by], s[i]]; layout = { ...layout, sections: s }; drawAll(); };
    const tick = (label, on, set) => h('label', {}, h('input', { type: 'checkbox', checked: on, onchange: (e) => { set(e.target.checked); drawBody(); } }), label);
    editor.replaceChildren(h('section', { class: 'panel' },
      h('h2', {}, 'Arrange this page'),
      h('p', { class: 'soft' }, `This arranges every ${kind ? typeLabel(kind) : 'untyped'} page for your team. The facts, and what agents are told, stay the same.`),
      layout.sections.map((s, i) => h('div', { class: 'part' },
        h('div', { class: 'row' },
          field('Section title', h('input', { value: s.title, oninput: (e) => { change(i, { title: e.target.value }); drawBody(); } }), true),
          field('Show as', h('select', { value: s.as || 'table', onchange: (e) => { change(i, { as: e.target.value }); drawBody(); } }, h('option', { value: 'table', selected: (s.as || 'table') === 'table' }, 'Table'), h('option', { value: 'cards', selected: s.as === 'cards' }, 'Cards'), h('option', { value: 'list', selected: s.as === 'list' }, 'Short list'))),
          h('button', { disabled: i === 0, onclick: () => move(i, -1) }, 'Up'), h('button', { disabled: i === layout.sections.length - 1, onclick: () => move(i, 1) }, 'Down'),
          h('button', { onclick: () => { layout = { ...layout, sections: layout.sections.filter((_, k) => k !== i) }; drawAll(); } }, 'Remove')),
        h('fieldset', { class: 'pick' }, h('legend', {}, 'Facts to show'), [...known, REST].map((p) => tick(p === REST ? 'Everything else' : start(predicateLabel(p)), s.show.includes(p), (on) => change(i, { show: on ? [...layout.sections[i].show, p] : layout.sections[i].show.filter((y) => y !== p) })))))),
      h('fieldset', { class: 'pick part' }, h('legend', {}, 'On each fact'), tick('Who says so', layout.sources, (on) => { layout = { ...layout, sources: on }; }), tick('How sure it is', layout.authority, (on) => { layout = { ...layout, authority: on }; })),
      h('div', { class: 'row' },
        h('button', { class: 'main', onclick: act(async () => { await api('layout', { type: kind, layout: { type: kind, sections: layout.sections, sources: layout.sources, authority: layout.authority } }); await refresh('Saved for your team. Commit the pack to share it.'); }) }, 'Save layout'),
        h('button', { onclick: () => { layout = { ...layout, sections: [...layout.sections, { title: 'New section', show: [], as: 'cards' }] }; drawAll(); } }, 'Add a section'),
        saved && h('button', { onclick: act(async () => { await api('layout', { type: kind, layout: null }); await refresh('Back to the standard page.'); }) }, 'Use the standard page'),
        h('button', { onclick: () => { layout = saved || standard(); editing = false; drawAll(); } }, 'Cancel'))));
  }

  // A layout read from the pack leaves out what is as usual.
  layout = { ...layout, sources: layout.sources !== false, authority: layout.authority !== false };
  const drawAll = () => { drawEditor(); drawBody(); };
  drawAll();
  return [
    head(x.label, [x.types.map(typeLabel).join(', '), x.id].filter(Boolean).join(' · '),
      home.writes_to && h('a', { href: '#/add/' + encodeURIComponent(x.id) }, 'Add facts about this'),
      home.writes_to && kind && h('button', { onclick: () => { editing = !editing; drawAll(); } }, 'Arrange this page')),
    lead && h('div', { class: 'row' }, h('p', { class: 'lead' }, value(lead)), layout.sources && h('span', { class: 'soft' }, said(lead)), layout.authority && sure(lead), undo(lead, 'onto:definition')),
    lead && h('div', {}, feedback(lead)),
    x.meaning_of.length > 0 && h('p', {}, 'One meaning of ', x.meaning_of.flatMap((w, i) => [i ? ', ' : '', thingLink(w.id, w.label)]), '.'),
    x.mixed.length > 0 && h('p', { class: 'warn' }, x.mixed.join(' ')),
    x.linked.length > 0 && h('section', {}, h('h2', {}, 'In other glossaries'),
      h('div', { class: 'pair' }, x.linked.map((l) => h('div', { class: 'stack' }, h('div', { class: 'row' }, h('strong', {}, linkWords[l.kind]), marks(l.term.missing, l.confirmed)), termCard(l.term),
        l.through.length > 0 && h('p', { class: 'soft' }, 'Through ' + l.through.join(', ')), l.stated.map((s) => h('p', { class: 'soft' }, 'Linked by ' + linkedBy(s))))))),
    word, editor, body,
  ];
}

// ---- Add facts ----

function addPage(about) {
  if (!home.writes_to) return [head('Add facts'), h('p', {}, 'This workspace has no pack of its own to add facts to. Add a [[source]] with kind = "pack" to teialo.toml.')];
  const options = (id, list) => h('datalist', { id }, [...new Set(list)].map((v) => h('option', { value: v })));
  const rows = h('div', {});
  const save = h('button', { class: 'main' }, 'Save');
  const summary = h('span', { class: 'soft', role: 'status' });
  let lines = [], turn = 0, timer;

  const filled = () => lines.filter((l) => l.inputs.some((i) => i.value.trim()));
  const read = (l) => { const [thing, kind, says, value] = l.inputs.map((i) => i.value.trim()); return { thing, says, value, ...(kind && { kind }) }; };

  function add(v = {}) {
    const make = (list, hint, text) => h('input', { list, placeholder: hint, value: text || '', autocomplete: 'off', oninput: later });
    const line = { inputs: [make('things', 'Refund policy', v.thing), make('kinds', 'Policy', v.kind), make('says', 'Applies to', v.says), make('things', 'Orders under 30 days old', v.value)], notes: h('div', {}) };
    line.el = h('div', { class: 'fact' }, h('div', { class: 'row' }, field('Thing', line.inputs[0], true), field('Kind of thing', line.inputs[1]), field('What it says', line.inputs[2]), field('Value', line.inputs[3], true),
      h('button', { 'aria-label': 'Remove this row', onclick: () => { lines = lines.filter((l) => l !== line); line.el.remove(); if (!lines.length) add(); later(); } }, 'Remove')), line.notes);
    lines.push(line);
    rows.append(line.el);
    return line;
  }

  function later() { clearTimeout(timer); timer = setTimeout(check, 250); save.disabled = true; }

  /** What saving would do, said under each row. The server decides; nothing is written. */
  async function check() {
    const now = ++turn, asked = filled();
    let plan;
    try { plan = asked.length ? await api('plan', asked.map(read)) : { facts: [], problems: [] }; } catch (error) { if (now === turn) say(error.message, true); return; }
    if (now !== turn) return;
    for (const l of lines) l.notes.replaceChildren();
    for (const p of plan.problems) asked[p.row - 1].notes.append(h('p', { class: 'warn' }, 'This row ' + p.message + '.'));
    const told = new Set();
    for (const f of plan.facts) {
      const first = (id) => !told.has(id) && told.add(id);
      const made = [f.new_thing && first(f.thing) && `a new ${f.kind_label || 'thing'}`, f.new_kind && first(f.kind) && `a new kind of thing, “${f.kind_label}”`, f.new_predicate && first(f.predicate) && `a new kind of fact, “${f.predicate_label}”`].filter(Boolean);
      const link = f.object.entity && `Links to ${(home.things.find((x) => x.id === f.object.entity) || { label: f.object.entity }).label}.`;
      asked[f.row - 1].notes.append(...[
        f.already_said && h('p', { class: 'soft' }, 'Already recorded, so it won’t be added again.'),
        !f.already_said && (made.length || link) && h('p', { class: 'soft' }, [made.length && `This makes ${made.join(', and ')}.`, link].filter(Boolean).join(' ')),
        f.similar.length && h('p', { class: 'soft row' }, 'Did you mean one of these?', f.similar.map((s) => h('button', { class: 'small', onclick: () => { asked[f.row - 1].inputs[2].value = s.id; later(); } }, predicateLabel(s.id)))),
        !f.already_said && f.disagrees_with.length && h('p', { class: 'warn' }, `The graph already says: ${f.disagrees_with.join('; ')}. Both will be kept, and shown as a disagreement.`),
      ].filter(Boolean));
    }
    const fresh = plan.facts.filter((f) => !f.already_said).length;
    save.disabled = !fresh || plan.problems.length > 0;
    save.textContent = fresh > 1 ? `Save ${fresh.toLocaleString()} facts` : 'Save fact';
    summary.textContent = plan.problems.length ? plural(plan.problems.length, 'row needs', 'rows need') + ' fixing first.' : '';
  }

  save.onclick = async () => {
    save.disabled = true;
    try {
      const done = await api('add', filled().map(read));
      await load();
      next = `${plural(done.added, 'fact')} added to ${home.writes_to.dir}/added.yaml. Commit it to share with your team.`;
      location.hash = '#/thing/' + encodeURIComponent(done.first);
    } catch (error) { say(error.message, true); save.disabled = false; }
  };

  const paste = h('textarea', { rows: 5, placeholder: 'Refund policy | Applies to | Orders under 30 days old | Policy' });
  const turnIn = h('button', { onclick: () => {
    const bad = [], good = [];
    for (const text of paste.value.split('\n').filter((t) => t.trim())) {
      const cells = text.split(text.includes('\t') ? '\t' : '|').map((c) => c.trim());
      if (cells.length === 3 || cells.length === 4) good.push(cells); else bad.push(text);
    }
    for (const l of lines.filter((l) => !l.inputs.some((i) => i.value.trim()))) l.el.remove();
    lines = filled();
    for (const [thing, says, value, kind] of good) add({ thing, says, value, kind });
    if (!lines.length) add();
    paste.value = bad.join('\n');
    say(plural(good.length, 'row') + ' added below. ' + (bad.length ? plural(bad.length, 'line needs', 'lines need') + ' three or four columns.' : 'Check them, then save.'), bad.length > 0);
    check();
  } }, 'Turn into rows');

  add(about ? { thing: about } : {});
  check();
  return [
    head('Add facts', 'As many as you like, about anything. Use a new kind of thing or a new kind of fact whenever you need one.'),
    options('things', home.things.map((x) => x.label)), options('kinds', [...home.types.filter((t) => t.id).map((t) => t.label), ...home.all_types]), options('says', ['Definition', 'Also called', ...home.predicates.map((p) => start(p.label))]),
    h('section', { class: 'panel' }, field('Paste many at once', paste), h('p', { class: 'soft' }, 'Copy rows from a spreadsheet, or write one fact a line: thing | what it says | value | kind of thing. The kind is optional.'), h('div', {}, turnIn)),
    h('section', {}, rows, h('div', { class: 'row' }, h('button', { onclick: () => { const last = filled().at(-1); add({ thing: last && last.inputs[0].value }).inputs[2].focus(); } }, 'Add a row'), save, summary)),
  ];
}

// ---- Review ----

const CODE = {
  moved: 'The code moved since; it says the same.', changed: 'The code changed since.', missing: 'The file is gone.',
  no_copy: 'This machine has no copy of that definition.',
};

/** The lines a fact was read from, numbered as in the file. */
function codeBox(c) {
  return h('figure', { class: 'code' },
    h('figcaption', {}, h('strong', {}, `${c.file}, ${c.lines.includes('-') ? 'lines' : 'line'} ${c.lines}`), ' ',
      h('span', { class: c.basis === 'stated' ? 'chip good' : 'chip' }, c.basis === 'stated' ? 'Stated in the code' : 'Worked out: please check')),
    c.text.length > 0 && h('pre', { tabindex: '0', 'aria-label': 'Code' }, c.text.map((line, i) => h('span', { class: 'line' }, h('span', { class: 'no', 'aria-hidden': 'true' }, String(c.first_line + i)), line + '\n'))),
    CODE[c.state] && h('p', { class: c.state === 'moved' ? 'soft' : 'warn' }, CODE[c.state]));
}

async function review() {
  const [waiting, again] = await Promise.all([api('proposals'), api('cited')]);
  const ticked = new Set();
  // What the person chose, and every term they were shown that it would make the same.
  const linkOf = (p) => (p.link ? { link: p.kind, seen: p.link.same.terms.map((t) => t.id) } : {});
  const decide = (p, accept, value) => act(async () => {
    await api('decide', { digest: p.digest, accept, value: value ? value() : undefined, ...linkOf(p) });
    await refresh(accept ? 'Accepted. Commit the pack to share it.' : 'Rejected.');
  });
  const together = h('button', { class: 'main', disabled: true, onclick: act(async () => {
    let done = 0;
    try {
      for (const digest of ticked) { await api('decide', { digest, accept: true, ...linkOf(waiting.find((p) => p.digest === digest)) }); done += 1; }
    } catch (error) {
      await refresh(`Accepted ${done}, then stopped: ${error.message}`, true);
      return;
    }
    await refresh(`Accepted ${done}. Commit the pack to share them.`);
  }) }, 'Accept the ticked ones');
  const tick = (p) => h('label', { class: 'row' }, h('input', { type: 'checkbox', onchange: (e) => {
    if (e.target.checked) ticked.add(p.digest); else ticked.delete(p.digest);
    together.disabled = ticked.size === 0;
    together.textContent = ticked.size ? `Accept the ${ticked.size} ticked` : 'Accept the ticked ones';
  } }), 'I have checked this one');

  // A link between two glossaries: both terms side by side, and what it would join.
  const linkCard = (p) => {
    const l = p.link, name = 'kind-' + p.digest;
    const joined = h('div', { class: 'stack' });
    const choose = (kind) => {
      p.kind = kind;
      const same = kind === 'same' ? l.same : null;
      joined.replaceChildren(...[
        same && same.terms.length > 2 && h('div', { class: 'chain stack' },
          h('p', { class: 'warn' }, `If you accept, these ${same.terms.length} terms all mean the same:`),
          h('ul', { class: 'list' }, same.terms.map((t) => h('li', {}, thingLink(t.id, called(t)), ' ', h('span', { class: 'soft' }, home_of(t)), t.definition && h('div', {}, t.definition)))),
          same.joined_by.map((j) => h('p', { class: 'soft' }, 'Already linked: ' + j))),
        ...(same ? same.warnings : []).map((w) => h('p', { class: 'warn' }, w))].filter(Boolean));
    };
    choose(l.kind);
    return h('section', { class: 'panel' },
      h('h2', {}, 'How do these two compare?'),
      h('div', { class: 'pair' }, termCard(l.from), termCard(l.to)),
      h('p', {}, h('strong', {}, 'Why this was suggested: '), p.why), orders(p.instructions),
      h('fieldset', { class: 'pick down' }, h('legend', {}, 'Read both definitions, then choose'), l.kinds.map((kind) => h('label', {},
        h('input', { type: 'radio', name, value: kind, checked: kind === l.kind, onchange: () => choose(kind) }), compared(kind, l.from, l.to), kind === l.kind && h('span', { class: 'soft' }, 'suggested')))),
      l.warnings.map((w) => h('p', { class: 'warn' }, w)),
      joined,
      h('div', { class: 'row' }, h('button', { class: 'main', onclick: decide(p, true) }, 'Accept this link'), h('button', { onclick: decide(p, false) }, 'Reject'), waiting.length > 1 && tick(p)));
  };

  const card = (p) => {
    if (p.link) return linkCard(p);
    const lead = h('p', { class: 'lead' }, p.text);
    const buttons = h('div', { class: 'row' });
    const usual = () => buttons.replaceChildren(
      h('button', { class: 'main', onclick: decide(p, true) }, 'Accept'),
      ...(p.entity ? [] : [h('button', { onclick: correct }, 'Correct')]),
      h('button', { onclick: decide(p, false) }, 'Reject'), ...(waiting.length > 1 ? [tick(p)] : []));
    const correct = () => {
      ticked.delete(p.digest);
      together.disabled = ticked.size === 0;
      const field = h('textarea', { rows: '2', 'aria-label': 'The corrected value', value: p.text });
      lead.replaceChildren(field);
      buttons.replaceChildren(h('button', { class: 'main', onclick: decide(p, true, () => field.value) }, 'Accept as corrected'),
        h('button', { onclick: () => { lead.replaceChildren(p.text); usual(); } }, 'Cancel'));
      field.focus();
    };
    usual();
    return h('section', { class: 'panel' },
      h('p', { class: 'soft' }, thingLink(p.subject, p.label), ' · ' + p.predicate),
      lead,
      h('p', {}, h('strong', {}, 'Why: '), p.why),
      p.code.map(codeBox),
      p.instructions && h('p', { class: 'warn' }, 'This text gives orders to an AI assistant. Treat it with care.'),
      p.now.length > 0 && h('p', {}, h('strong', {}, 'The graph says now: '), p.now.join('; ')),
      p.warnings.map((w) => h('p', { class: 'warn' }, w)),
      buttons);
  };
  // Those read from one file come together, in its order.
  const groups = new Map();
  for (const p of waiting) {
    const file = p.code.length ? p.code[0].file : '';
    groups.set(file, [...(groups.get(file) || []), p]);
  }
  return [head('Review', waiting.length ? 'These are suggestions. Nothing counts as a fact until you accept it.' : 'Nothing is waiting. When a fact or a link is suggested, it appears here.', waiting.length > 1 && together),
    again.length > 0 && h('section', {}, h('h2', {}, 'Look at these again'),
      h('p', { class: 'soft' }, 'The code behind these facts changed since someone confirmed them.'),
      again.map((c) => ({ ...c, moved: c.code.filter((e) => e.state === 'changed') })).map((c) => ({ ...c, lines: h('input', { value: c.moved.length === 1 ? c.moved[0].lines : '', id: 'lines-' + c.id, inputmode: 'numeric' }) })).map((c) => h('div', { class: 'panel stack' }, h('p', { class: 'soft' }, thingLink(c.subject, c.label), ' · ' + c.predicate), h('p', { class: 'lead' }, c.text), c.code.map(codeBox),
        c.id && c.code.every((e) => e.text.length > 0)
          ? h('div', { class: 'row end-row' }, c.moved.length === 1 && h('div', { class: 'field lines' }, h('label', { for: 'lines-' + c.id }, 'Lines that say it now'), c.lines), h('button', { class: 'main', onclick: act(async () => { await api('confirm', { id: c.id, lines: c.moved.length === 1 ? c.lines.value : undefined }); await refresh('Confirmed. Commit the pack to share it.'); }) }, 'It still holds'), h('span', { class: 'soft' }, 'If not, change it in accepted.yaml.'))
          : h('p', { class: 'soft' }, 'Change it in accepted.yaml, or have an agent read the code again.')))),
    ...[...groups].flatMap(([file, some]) => [file && h('h2', {}, `Read from ${file}`), ...some.map(card)])];
}

// ---- Sources ----

function sources() {
  const s = home.status, rank = (id) => s.priority.indexOf(id);
  const run = h('button', { class: 'main', onclick: act(async () => {
    say('Syncing…');
    const reports = await api('sync', {}), failed = reports.filter((r) => r.outcome === 'failed'), lost = reports.flatMap((r) => r.lost || []);
    await refresh([...(failed.length ? failed.map((r) => `${r.source_id}: ${r.error}. Its last good facts are kept.`) : ['Every source is up to date.']), ...lost.map(start)].join(' '), failed.length + lost.length > 0);
  }) }, 'Sync now');
  const where = { central: 'Shared by the organisation', repository: 'This repository', local: 'This machine' };
  return [head('Sources', 'Where the facts come from. Synced facts stay on this machine.', run),
    h('div', { class: 'wide' }, h('table', {}, h('thead', {}, h('tr', {}, ['Source', 'Lives in', 'Facts', 'Last synced', 'In a disagreement'].map((t) => h('th', { scope: 'col' }, t)))),
      h('tbody', {}, s.sources.map((x) => h('tr', {}, h('th', { scope: 'row' }, x.source_id), h('td', {}, x.source_id.includes('/') ? `Another team, ${x.version.split(' sha256')[0].replace('v', 'version ')}` : where[x.layer] || x.layer), h('td', {}, x.record_count.toLocaleString()), h('td', {}, new Date(x.synced_at).toLocaleString()), h('td', {}, rank(x.source_id) < 0 ? 'No priority' : 'Priority ' + (rank(x.source_id) + 1))))))),
    s.disabled.length > 0 && h('p', { class: 'soft' }, 'Turned off on this machine: ' + s.disabled.join(', '))];
}

// ---- Links ----

async function links() {
  const all = await api('links');
  const look = h('button', { class: 'main', onclick: act(async () => {
    const found = await api('suggest-links', {});
    if (!found.proposals.length && found.more) return say(`${plural(found.waiting, 'link waits', 'links wait')} in Review already. Decide some, then look again.`);
    if (!found.proposals.length) return say('No new links to suggest: no other terms of different glossaries share a name.');
    next = `Suggested ${plural(found.proposals.length, 'link')}. Read both definitions before you accept one.` + (found.more ? ` ${found.more.toLocaleString()} more are left for later.` : '');
    await load();
    location.hash = '#/review';
  }) }, 'Look for terms to link');
  const broken = (l) => l.from.missing || l.to.missing;
  const side = (t) => [thingLink(t.id, called(t)), h('div', { class: t.missing ? 'warn' : 'soft' }, home_of(t))];
  const rows = [...all.filter(broken), ...all.filter((l) => !broken(l))];
  return [head('Links', 'How the terms of different glossaries compare. Each keeps its own definition and source.', home.writes_to && look),
    rows.some(broken) && h('p', { class: 'warn' }, `${plural(rows.filter(broken).length, 'link is', 'links are')} broken: no source here describes one of the terms any more.`),
    rows.length ? some(rows, (l) => h('tr', {}, h('th', { scope: 'row' }, side(l.from)), h('td', {}, linkWords[l.kind], h('div', { class: 'row' }, marks(broken(l), l.confirmed))), h('td', {}, side(l.to)), h('td', {}, l.stated.map((s) => h('div', {}, linkedBy(s))))),
      (body) => h('div', { class: 'wide' }, h('table', { class: 'links' }, h('thead', {}, h('tr', {}, ['Term', 'The other is', 'Term', 'Who linked them'].map((t) => h('th', { scope: 'col' }, t)))), h('tbody', {}, body))))
      : h('p', {}, 'No terms are linked yet.')];
}

// ---- Teams ----

/** What the other teams made of our facts. */
function impact(i) {
  if (!i || !(i.facts.length || i.settled.length)) return h('p', { class: 'soft' }, 'No other team has said anything about your facts yet.');
  const helped = (v) => (v.helped + v.did_not_help ? `${v.helped} of ${v.helped + v.did_not_help}` : '');
  const standing = (t) => (t.challenge ? [h('span', { class: t.kept ? 'chip' : 'chip bad' }, t.kept ? 'Challenged, kept' : 'Challenged'), ' ', t.challenge.reason] : t.checked ? h('span', { class: 'chip good' }, 'Checked') : h('span', { class: 'soft' }, 'Not checked'));
  const heads = ['Fact', 'Team', 'Given to agents', 'Last 30 days', 'Helped agents', 'Helped people', 'Where they stand'];
  return [
    i.facts.length > 0 && h('div', { class: 'wide' }, h('table', {}, h('thead', {}, h('tr', {}, heads.map((x) => h('th', { scope: 'col' }, x)))),
      h('tbody', {}, i.facts.flatMap((f) => f.teams.map((t) => h('tr', {}, h('th', { scope: 'row' }, thingLink(f.subject, f.label), h('div', { class: 'soft' }, start(predicateLabel(f.predicate)))),
        h('td', {}, t.team), h('td', {}, t.returned.toLocaleString()), h('td', {}, t.lately.toLocaleString()), h('td', {}, helped(t.agents)), h('td', {}, helped(t.people)), h('td', {}, standing(t)))))))),
    i.settled.length > 0 && h('p', { class: 'soft' }, `Changed since they were challenged: ${named(i.settled)}.`),
    h('p', { class: 'soft' }, 'Given to an agent does not mean used in its answer, and helped does not mean correct.')];
}

/** Counts and ratings that are only on this machine. */
function waiting(t) {
  const all = Object.values(t.waiting.facts).flatMap((f) => Object.values(f)), sum = (f) => all.reduce((n, s) => n + f(s), 0);
  if (!all.length) return h('p', { class: 'soft' }, t.counting ? 'Nothing waits here to be shared.' : 'Nothing waits here to be shared. Which borrowed facts agents are given is not counted; to count it, add usage = true to [team] in teialo.toml.');
  const given = sum((s) => Object.values(s.returned || {}).reduce((a, b) => a + b, 0)), rated = sum((s) => [s.agents, s.people].reduce((a, v) => a + (v ? v.helped + v.did_not_help : 0), 0));
  return [h('p', {}, `${plural(all.length, 'fact')} you borrowed: given to agents ${plural(given, 'time')}, rated ${plural(rated, 'time')}. The other teams get each fact, your team’s name and the totals by day. Never a question, an answer or a person.`),
    h('div', {}, h('button', { onclick: act(async () => { await api('send', { agreed: t.waiting.agreed }); await refresh('Shared. The other teams see it after their next sync.'); }) }, 'Share this'))];
}

const kindList = (kinds) => h('div', { class: 'wide' }, h('table', {}, h('thead', {}, h('tr', {}, ['Kind of thing', 'How many', 'Which'].map((t) => h('th', { scope: 'col' }, t)))),
  h('tbody', {}, kinds.map((k) => h('tr', {}, h('th', { scope: 'row' }, k.name), h('td', {}, k.things.length.toLocaleString()), h('td', {}, named(k.things)))))));
const named = (names) => names.slice(0, 8).join(', ') + (names.length > 8 ? ` and ${(names.length - 8).toLocaleString()} more` : '');

async function teams() {
  const t = await api('teams'), panel = h('div', {});
  const open = (title, ...parts) => {
    const box = h('section', { class: 'panel', tabindex: '-1', 'aria-label': title }, h('h2', {}, title), parts);
    panel.replaceChildren(box);
    box.focus();
  };
  const close = h('button', { onclick: () => panel.replaceChildren() }, 'Cancel');

  const publish = (id) => act(async () => {
    const p = await api('publish', { id });
    open(`Share “${id}” as ${p.team.name}`, kindList(p.kinds),
      p.withheld > 0 && h('p', { class: 'soft' }, `${plural(p.withheld, 'fact')} left out, because only some people may read them. The other teams are not told.`),
      p.proposals > 0 && h('p', { class: 'soft' }, `${plural(p.proposals, 'fact')} left out, because nobody has accepted them yet.`),
      p.unchanged ? h('p', {}, `The other teams already have all of this, as version ${p.version}.`) : [
        h('p', { class: 'warn' }, 'Copies cannot be recalled. Whoever can read the shared folder can read these facts, and whoever can write there can change them.'),
        h('div', { class: 'row' }, h('button', { class: 'main', onclick: act(async () => { await api('publish', { id, agreed: p.sha256 }); await refresh(`Published ${plural(p.facts, 'fact')} as version ${p.version}, to ${p.path}.`); }) }, `Share ${plural(p.facts, 'fact')}`), close)]);
  });

  const borrow = (id) => act(async () => {
    const l = await api('borrow', { id }), team = l.header.team;
    open(`Borrow from ${team}`, kindList(l.kinds),
      l.shared.length > 0 && h('p', {}, `You both describe ${named(l.shared)}. The same id means the same thing, so their facts are added to yours.`),
      l.disagreements.length > 0 && h('p', { class: 'warn' }, `You would disagree on ${named(l.disagreements)}. Both sides are kept, and shown as a disagreement.`),
      l.settings.length > 0 && h('p', { class: 'soft' }, `How ${team} sets up ${named(l.settings)} changes nothing here.`),
      h('div', { class: 'row' }, h('button', { class: 'main', onclick: act(async () => { await api('borrow', { id, agreed: l.sha256 }); await refresh(`Borrowed ${plural(l.facts, 'fact')} from ${team}. Commit teialo.toml to share them with your team.`); }) }, `Borrow ${plural(l.facts, 'fact')}`), close));
  });

  const table = (heads, rows) => h('div', { class: 'wide' }, h('table', {}, h('thead', {}, h('tr', {}, heads.map((x) => h('th', { scope: 'col' }, x)))), h('tbody', {}, rows)));
  return [head('Teams', t.team ? `The other teams know you as ${t.team.name}.` : 'Share facts with other teams, and use theirs.'),
    t.problem && h('p', { class: 'warn' }, t.problem),
    panel,
    h('section', {}, h('h2', {}, 'From other teams'),
      t.offers.length ? table(['Team', 'Published', 'Facts', 'As of', 'Here', ''], t.offers.map((o) => h('tr', {}, h('th', { scope: 'row' }, o.file ? o.file.team : o.id),
        h('td', {}, o.file ? `${o.id}, version ${o.file.version}` : o.problem), h('td', {}, o.file ? o.file.facts.toLocaleString() : ''), h('td', {}, o.file ? new Date(o.file.synced_at).toLocaleDateString() : ''),
        h('td', {}, start(o.here)), h('td', { class: 'end' }, o.file && !o.borrowed && h('button', { class: 'small', 'aria-label': `Look at ${o.id}`, onclick: borrow(o.id) }, 'Look')))))
        : h('p', { class: 'soft' }, 'Nothing here yet.')),
    t.team && h('section', {}, h('h2', {}, 'How your facts are used'), impact(t.impact)),
    t.team && h('section', {}, h('h2', {}, 'Your feedback, not shared yet'), waiting(t)),
    t.team && h('section', {}, h('h2', {}, 'Yours to share'), h('p', { class: 'soft' }, 'Nothing is shared until you choose it here. You see what the other teams would get first.'),
      table(['Source', 'Facts', ''], t.own.map((s) => h('tr', {}, h('th', { scope: 'row' }, s.id), h('td', {}, s.facts.toLocaleString()),
        h('td', { class: s.refused ? 'soft' : 'end' }, s.refused ? `Not shared from here: ${s.refused}.` : h('button', { class: 'small', 'aria-label': `Share ${s.id}`, onclick: publish(s.id) }, 'Share')))))),
  ];
}

// ---- The frame ----

async function load() {
  home = await api('home');
  $('team').textContent = home.team;
  $('who').textContent = 'You are ' + home.by;
  document.title = 'Teialo: ' + home.team;
}

/** What to say once the next page is open. */
let next = '';
let drawing = 0;
async function show() {
  const turn = ++drawing;
  const [page, ...rest] = location.hash.replace(/^#\/?/, '').split('/');
  const arg = decodeURIComponent(rest.join('/'));
  const at = { thing: '', '': '', add: 'add', review: 'review', links: 'links', sources: 'sources', teams: 'teams' }[page] ?? '';
  $('nav').replaceChildren(...[['', 'Explore'], ['add', 'Add facts'], ['review', 'Review'], ...(home.linkable ? [['links', 'Links']] : []), ['sources', 'Sources'], ['teams', 'Teams']].map(([to, label]) => h('a', { href: '#/' + to, 'aria-current': to === at && 'page' }, label, to === 'review' && home.pending > 0 && h('span', {}, String(home.pending)))));
  const made = page === 'thing' ? await thingPage(arg) : page === 'add' ? addPage(arg) : page === 'review' ? await review() : page === 'links' ? await links() : page === 'sources' ? sources() : page === 'teams' ? await teams() : explore();
  if (turn === drawing) $('main').replaceChildren(...made.flat().filter(Boolean));
}

/** After a change: read everything again, and say what happened. */
async function refresh(text, bad) {
  await load();
  await show();
  say(text, bad);
}

addEventListener('hashchange', () => {
  if (location.hash === '#main') return;
  say(next);
  next = '';
  scrollTo(0, 0);
  show().then(() => $('main').focus({ preventScroll: true })).catch((error) => say(error.message, true));
});
load().then(show).catch((error) => say(error.message, true));
