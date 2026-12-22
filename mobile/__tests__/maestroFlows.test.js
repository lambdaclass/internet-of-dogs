/**
 * The Maestro flows (`.maestro/`) need a phone, so nothing else here notices
 * when a `testID` they use is renamed: check that the source still has it.
 */

const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const FLOWS = path.join(ROOT, '.maestro');

function sources(directory) {
  return fs
    .readdirSync(directory, { withFileTypes: true })
    .flatMap(entry =>
      entry.isDirectory()
        ? sources(path.join(directory, entry.name))
        : [fs.readFileSync(path.join(directory, entry.name), 'utf8')],
    );
}

const code = sources(path.join(ROOT, 'src')).join('\n');

/** `testID="a"`, `tabBarButtonTestID: 'a'` and `` testID={`a-${id}`} `` as `a` and `a-*`. */
const testIDs = new Set(
  [...code.matchAll(/testID(?:=|: )\{?(["'`])(.+?)\1/gi)].map(match =>
    match[2].replace(/\$\{.+$/, '*'),
  ),
);

const flows = fs
  .readdirSync(FLOWS)
  .filter(name => name.endsWith('.yaml') && name !== 'config.yaml');

/** The IDs in a flow; `a|b` is two, and a pattern or a variable ends in `*`. */
function idsOf(flow) {
  const text = fs.readFileSync(path.join(FLOWS, flow), 'utf8');
  return [...text.matchAll(/^\s*(?:- )?id: '(.+)'$/gm)]
    .flatMap(match => match[1].split(/\|(?!\|)(?<!\|\|)/))
    .map(id => id.replace(/(\.\*|\$\{.+)$/, '*'));
}

function exists(id) {
  return (
    testIDs.has(id) ||
    // An option of a `SegmentedControl` or an item: `history-range-24h`.
    [...id.matchAll(/-/g)].some(({ index }) => {
      const prefix = id.slice(0, index);
      return testIDs.has(`${prefix}-*`) || testIDs.has(prefix);
    })
  );
}

it.each(flows)('%s only uses test IDs of the app', flow => {
  const ids = idsOf(flow);
  expect(ids.length).toBeGreaterThan(0);
  expect(ids.filter(id => !exists(id))).toEqual([]);
});

it('runs every flow, the sign-in first', () => {
  const config = fs.readFileSync(path.join(FLOWS, 'config.yaml'), 'utf8');
  const order = [...config.matchAll(/^ {4}- (\w+)$/gm)].map(match => match[1]);
  expect(order[0]).toBe('sign_in_demo');
  expect([...order].sort()).toEqual(
    flows.map(name => name.replace('.yaml', '')).sort(),
  );
});
