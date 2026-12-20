// The .tlua grammar: its words are keywords only where the parser reads them so
// (docs/TLUA.md, "Contextual words"). Run: npm run test:grammar
//
// `source.lua` is a stub with no patterns, so every `.tlua` scope seen here
// comes from tlua.tmLanguage.json.
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import vsctm from 'vscode-textmate';
import oniguruma from 'vscode-oniguruma';

const require = createRequire(import.meta.url);
const here = (p) => fileURLToPath(new URL(p, import.meta.url));
await oniguruma.loadWASM(readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm')).buffer);
const registry = new vsctm.Registry({
  onigLib: Promise.resolve({ createOnigScanner: (s) => new oniguruma.OnigScanner(s), createOnigString: (s) => new oniguruma.OnigString(s) }),
  loadGrammar: async (scope) => {
    if (scope === 'source.tlua') return vsctm.parseRawGrammar(readFileSync(here('./tlua.tmLanguage.json'), 'utf8'), 'tlua.tmLanguage.json');
    if (scope === 'source.lua') return { scopeName: 'source.lua', patterns: [] };
    return null;
  },
});
const grammar = await registry.loadGrammar('source.tlua');

/** The `.tlua` scope of each token of `line` that has one, as `text=scope`. */
function scopes(line) {
  const { tokens } = grammar.tokenizeLine(line, vsctm.INITIAL);
  return tokens
    .map((t) => [line.slice(t.startIndex, t.endIndex).trim(), t.scopes[t.scopes.length - 1]])
    .filter(([text, scope]) => text && scope.endsWith('.tlua') && scope !== 'source.tlua')
    .map(([text, scope]) => `${text}=${scope.split('.').slice(0, -1).join('.')}`);
}

const cases = [
  // Declarations.
  ['type Id = string | integer', ['type=storage.type.type', 'Id=entity.name.type.alias']],
  ['type Pair<T> = { a: T }', ['type=storage.type.type', 'Pair=entity.name.type.alias']],
  ['export type Id = string', ['export=keyword.control.export', 'type=storage.type.type', 'Id=entity.name.type.alias']],
  ['interface Shop extends Base {', ['interface=storage.type.interface', 'Shop=entity.name.type.interface', 'extends=storage.modifier.extends', 'Base=entity.other.inherited-class']],
  ["declare event 'shop:buy'(item: string)", ['declare=storage.type.declare', 'event=storage.modifier.declare', ':=punctuation.separator.type', 'string=entity.name.type']],
  ['declare global config: Conf', ['declare=storage.type.declare', 'global=storage.modifier.declare']],
  ["import { a, b as c } from './m'", ['import=keyword.control.import', 'as=keyword.control.import', 'from=keyword.control.import']],
  ['export function buy(s: Shop): boolean return true end', ['export=keyword.control.export', ':=punctuation.separator.type', 'Shop=entity.name.type', ':=punctuation.separator.type', 'boolean=entity.name.type']],
  ['function id<T>(x: T): T return x end', ['<T>=meta.type.parameters', ':=punctuation.separator.type', 'T=entity.name.type', ':=punctuation.separator.type', 'T=entity.name.type']],
  ['local n: integer = 1', [':=punctuation.separator.type', 'integer=entity.name.type']],
  ['local k: keyof Item = \'a\'', [':=punctuation.separator.type', 'keyof=keyword.operator.type', 'Item=entity.name.type']],
  ['local c: typeof Config = v', [':=punctuation.separator.type', 'typeof=keyword.operator.type', 'Config=entity.name.type']],
  ['local function f(k: keyof Item) end', [':=punctuation.separator.type', 'keyof=keyword.operator.type', 'Item=entity.name.type']],
  ['local function f(a?: number, ...: any) end', ['?:=punctuation.separator.type', 'number=entity.name.type', ':=punctuation.separator.type', 'any=entity.name.type']],
  ['local it = json.decode(s) as Item', ['as=keyword.operator.cast', 'Item=entity.name.type']],
  ['local c = { a = 1 } satisfies Conf', ['satisfies=keyword.operator.cast', 'Conf=entity.name.type']],
  ['local t = {} as { a: integer }', ['as=keyword.operator.cast']],
  // The same words as Lua: no `.tlua` scope.
  ['if type(x) == "table" then end', []],
  ['local type = type', []],
  ['type = 1', []],
  ['declare(x)', []],
  ['local declare = 1', []],
  ['local as = 1', []],
  ['return as', []],
  ['f(as, b)', []],
  ['t.as = as + 1', []],
  ['interface(x)', []],
  ['import(x)', []],
  ['local export = {}', []],
  // A method call is not a type.
  ['local v = obj:method(x)', []],
  ['f():g()', []],
  ['print(a:b())', []],
];

let failed = 0;
for (const [line, want] of cases) {
  try {
    assert.deepEqual(scopes(line), want);
  } catch {
    failed++;
    console.error(`FAIL ${JSON.stringify(line)}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(scopes(line))}`);
  }
}
console.log(`${cases.length - failed}/${cases.length} grammar cases pass`);
process.exit(failed ? 1 : 0);
