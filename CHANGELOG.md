# Changelog

## [1.19.1](https://github.com/TGIANN/cfx-lua-ls/compare/v1.19.0...v1.19.1) (2026-12-14)


### Bug Fixes

* doc binding follows LuaLS, last open gaps ([#43](https://github.com/TGIANN/cfx-lua-ls/issues/43)) ([635a411](https://github.com/TGIANN/cfx-lua-ls/commit/635a411adc85839cff1a612647097586a1af9716))

## [1.19.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.18.0...v1.19.0) (2026-12-14)


### New Features

* .tlua files get their own icon in VS Code ([4c1e9de](https://github.com/TGIANN/cfx-lua-ls/commit/4c1e9de2536635a485833c1752d42b0df2861d2a))
* an interface cast types a global in every file ([dc7f5bc](https://github.com/TGIANN/cfx-lua-ls/commit/dc7f5bc1883cda1c8bbbc19ddbd5e4b6ae088ce1))
* check reads the resources a checked one imports ([a7ceaed](https://github.com/TGIANN/cfx-lua-ls/commit/a7ceaed0e6ffa9343a26629f6b74e83e3f55f78e))
* **nui:** RegisterNUICallback handlers take the page's types; read NuiCallbacks / NuiMessages; pages outside the resource; calls through fun-typed values are checked ([1a868f8](https://github.com/TGIANN/cfx-lua-ls/commit/1a868f80f18d988288499c09e2099d3b6cd5473b))
* **nui:** sent NUI and event data is checked by the type engine for any value; table field values too; no duplicate cb finding ([7a218a0](https://github.com/TGIANN/cfx-lua-ls/commit/7a218a004ca0e6bdf280a709175c0c640e3367dd))
* read stream_enhanced next to stream ([a7ceaed](https://github.com/TGIANN/cfx-lua-ls/commit/a7ceaed0e6ffa9343a26629f6b74e83e3f55f78e))
* **tlua:** A & B, keyof T and T['k'] in inline types; utility types are built-in names; type operators keep the caller's cast depth ([0593e95](https://github.com/TGIANN/cfx-lua-ls/commit/0593e95d0ba84a71245fefd63b53d16439633ddf))
* **tlua:** asserts v is T narrows the argument after the call ([a402884](https://github.com/TGIANN/cfx-lua-ls/commit/a402884b5b00cd0be9ac3cc67400e683f1722eba))
* **tlua:** v satisfies T checks a value against T and keeps its own type ([e3cbfa7](https://github.com/TGIANN/cfx-lua-ls/commit/e3cbfa7dd82682ac6c76eae84260f4c52cd5efbb))
* **tlua:** x! takes nil away from a value's type; the build and the formatter drop and keep the ! as types ([6a39b3c](https://github.com/TGIANN/cfx-lua-ls/commit/6a39b3c47f9837d10e586d48bd4fa1d24ff6ae71))
* **types:** A & B, keyof T, T['k'] and TypeScript's utility types in doc types ([d331ff6](https://github.com/TGIANN/cfx-lua-ls/commit/d331ff69a48e7cde0a56601229940708449b2920))
* **types:** as const gives a value's literal readonly shape; the parity table has no open rows ([494441c](https://github.com/TGIANN/cfx-lua-ls/commit/494441ca4acd0a53344e6aaf76697e889f2056f4))
* **types:** readonly fields in .tlua and doc table types, Readonly&lt;T&gt;; type/readonly-write reports a write outside the function that makes the table ([1fdf73e](https://github.com/TGIANN/cfx-lua-ls/commit/1fdf73ed5f76c9ca31e73bf82de7878c978d887b))
* **types:** type predicates, .tlua v is T and EmmyLua's TypeGuard&lt;T&gt;, narrow the tested argument ([ff93c0b](https://github.com/TGIANN/cfx-lua-ls/commit/ff93c0b44aa9b69e1791cdeea1995acfcf57975a))
* **types:** typeof x in .tlua and doc types, a top-level local or global's type; a local read only by typeof is not unused ([c6bc1d5](https://github.com/TGIANN/cfx-lua-ls/commit/c6bc1d594713cf64000bc41a42d3f7dea3560ea9))
* **types:** TypeScript-style type forms for .tlua and doc types; NUI types through the type engine ([fc41df4](https://github.com/TGIANN/cfx-lua-ls/commit/fc41df46e43f8780986a9cbcc4915e8aa70142bc))


### Bug Fixes

* a call to a value nothing types gives unknown past its first value, not nil ([4e09f2a](https://github.com/TGIANN/cfx-lua-ls/commit/4e09f2a55413290a3ecae3fb05555884fa611cf6))
* a cast types only what it defines; a file that sets a global untyped writes its fields freely ([7a28515](https://github.com/TGIANN/cfx-lua-ls/commit/7a2851565af08225e2dc9ed3f0d1c9e9433e9db3))
* a table field's trailing ---[@type](https://github.com/type) and its cast type it ([8db7c97](https://github.com/TGIANN/cfx-lua-ls/commit/8db7c971cdca507a1c14c75002a278fd7876c9cc))
* a typed global is a table after G = {} only in its flow; review fixes ([11eb27d](https://github.com/TGIANN/cfx-lua-ls/commit/11eb27d726d59dbddc58a9c12e39269989498720))
* a typed global's flow merges the branches of an if; G = nil gives back the declared type ([e781a94](https://github.com/TGIANN/cfx-lua-ls/commit/e781a9441b51b0e4dc5afea4d3c74215dd749ab2))
* a typed global's flow: handlers see it where written, any untyped write counts, do/repeat bodies run; aliases resolve ([6166dbb](https://github.com/TGIANN/cfx-lua-ls/commit/6166dbb2b94e40b65ef90f19dbc7de7e4fbdfd05))
* a weak cast keeps a table's fields; hover keeps a typed field's literal ([e039e58](https://github.com/TGIANN/cfx-lua-ls/commit/e039e5849b344d78ded4247964948109aa25d6df))
* aliases of classes type globals in every file; tests for casts and the global's flow ([8e3d249](https://github.com/TGIANN/cfx-lua-ls/commit/8e3d249d77089f25faffe8444aeb9ee6cc53c06b))
* **library:** natives refreshed from docs.fivem.net ([#40](https://github.com/TGIANN/cfx-lua-ls/issues/40)) ([0366976](https://github.com/TGIANN/cfx-lua-ls/commit/03669766a60a97639778b8a27216f3c8ec628014))
* **nui:** pages outside the resource are found past apostrophes in config comments; object values with comparisons read whole; a once-sent local table checked as its constructor ([6305385](https://github.com/TGIANN/cfx-lua-ls/commit/630538593d5107c544a0c25097c66dd5aa3dfda2))
* parent class fields keep their type, list constructors bind T[], overloads take their arguments ([e99ac70](https://github.com/TGIANN/cfx-lua-ls/commit/e99ac701d2f493f45c25af2a68a33160f6a5ab8f))
* review findings in typed globals, NUI types and TypeScript parity ([fa28bf9](https://github.com/TGIANN/cfx-lua-ls/commit/fa28bf9a2f7f4dc307bd3388caaf6ae72bfae75e))
* **tlua:** a keyof chain stays under the parser's depth guard ([a162789](https://github.com/TGIANN/cfx-lua-ls/commit/a1627895c16b1339d8dc0db4fc6ee3ebe86d56dc))
* **tlua:** x! and satisfies pass through every value reader; a stray ! is an error; the inline type operators match their doc spellings ([664616d](https://github.com/TGIANN/cfx-lua-ls/commit/664616dc727a87c3d4f135a35e01d84df9e88a91))
* typed globals and table fields follow their docs and casts ([d0d365e](https://github.com/TGIANN/cfx-lua-ls/commit/d0d365ea255a5ab2e7c0418b6eaf2c4f2e08f9c4))
* **types:** a for-in iterator cast with as keeps the cast's type ([e56e169](https://github.com/TGIANN/cfx-lua-ls/commit/e56e16955a70b19f7f1ed81bf27548def7f51bfb))
* **types:** an assigned call keeps its type check through ! and satisfies ([dabbd8d](https://github.com/TGIANN/cfx-lua-ls/commit/dabbd8d50c8db34714007ca203c28e8e6347f853))
* **types:** typeof and as const reach other files and meta; never, void and if/elseif exhaustiveness; TypeGuard narrows the true branch only; readonly-write is a strict error ([76658ae](https://github.com/TGIANN/cfx-lua-ls/commit/76658aed28f7298e946abe19cf761e07a4db841f))
* **types:** wrapped calls keep their values' types; global flow stays linear ([bdd1eeb](https://github.com/TGIANN/cfx-lua-ls/commit/bdd1eeb387c2d997de0b6fb6b79f1bfdb6e8a671))


### Performance

* **types:** an asserts callee is read only for a call the local is given to ([6186a36](https://github.com/TGIANN/cfx-lua-ls/commit/6186a36f49e29a613cc901d764e0ce0df3ae5b7b))
* **types:** typeof heads are read only in files that mention typeof; docs: the parity table's scope and the last rows ([4152bb4](https://github.com/TGIANN/cfx-lua-ls/commit/4152bb4ae3c0af2e4b76d67d71884562762cb13e))

## [1.18.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.17.0...v1.18.0) (2026-12-13)


### New Features

* ---[@diagnostic](https://github.com/diagnostic) expect-error; build stops on strict errors (T3) ([284b823](https://github.com/TGIANN/cfx-lua-ls/commit/284b82372f036d3fa1ab05d697019946216c2187))
* **cli:** build and watch .tlua files into CfxLua ([f744192](https://github.com/TGIANN/cfx-lua-ls/commit/f7441921ea42c24a54dfa7bc71841b1086fe19d5))
* **cli:** refuse to write a .tlua build that is not valid CfxLua ([3ff8398](https://github.com/TGIANN/cfx-lua-ls/commit/3ff83982c6da388cb95003c591053a60423282ba))
* **editors:** send .tlua files to the server in VS Code and Zed ([0802fcd](https://github.com/TGIANN/cfx-lua-ls/commit/0802fcd05d37d31d31f916316e7ad3977cd77cf1))
* **ide:** .tlua strict profile and contextual typing (T3) ([fbdf543](https://github.com/TGIANN/cfx-lua-ls/commit/fbdf5436d7068ef9abfb68282265c2068396b4e0))
* **ide:** a .tlua file sees the classes other files declare when its code names them ([bd12cd1](https://github.com/TGIANN/cfx-lua-ls/commit/bd12cd1b66c5289e4d3831bb4a87b54da4c00af8))
* **ide:** a .tlua function's own annotations reach the index wherever it is (exports, handlers, table fields) ([104090c](https://github.com/TGIANN/cfx-lua-ls/commit/104090c4ae55c6d93c69c333e37b08bcad7052cb))
* **ide:** editor features on .tlua type names ([2dae8cc](https://github.com/TGIANN/cfx-lua-ls/commit/2dae8cc0c74a63c66fa918b5ab5bd3903ef66f92))
* **ide:** read .tlua files in the workspace, check and the LSP; the built .lua stands aside ([80aa0b6](https://github.com/TGIANN/cfx-lua-ls/commit/80aa0b6a70a02bc0cf6d659cb828f65f82420f7e))
* **ide:** read .tlua inline types as the doc tags they stand for ([71e7a69](https://github.com/TGIANN/cfx-lua-ls/commit/71e7a69fe76b6e1f0241633fe157677444959b23))
* **ide:** undefined type names in .tlua annotations, and x as T typed as T ([f130c1e](https://github.com/TGIANN/cfx-lua-ls/commit/f130c1e76199e0ddb2c75eed3688091d2cb48b9b))
* **library:** callback types of natives and FiveM events ([a6b1603](https://github.com/TGIANN/cfx-lua-ls/commit/a6b160388f3dd91ea3ff6d73bc6faf52c6595c15))
* **syntax:** a Parse knows whether it was read as .tlua ([e48e91b](https://github.com/TGIANN/cfx-lua-ls/commit/e48e91ba245f6d78f3ca7a923e536483a6be7ded))
* **syntax:** parse .tlua (CfxLua with inline types) and erase its types ([749a5dd](https://github.com/TGIANN/cfx-lua-ls/commit/749a5dd8186c27d9c33516cdc243e7b303523e70))
* **tlua:** declare event / state / export (T5) ([d03afc8](https://github.com/TGIANN/cfx-lua-ls/commit/d03afc8b0349e2a061f0da3d9dc9c36fa52470b5))
* **tlua:** import / export modules (T4); obj:m() returning its object types a global (G1) ([722ac83](https://github.com/TGIANN/cfx-lua-ls/commit/722ac83f223ca99696b86e2bc076c643ad4801b2))
* **tlua:** interface rules: a function's signature against its target, closed interfaces in every file ([992dbb3](https://github.com/TGIANN/cfx-lua-ls/commit/992dbb32e04c5bc70dc91ba6f0aa1ebdd5265a1a))
* **tlua:** typed CfxLua (.tlua) and faster global lookups ([1337375](https://github.com/TGIANN/cfx-lua-ls/commit/13373755099826580af25dc0d435561933ca4663))
* **tlua:** typed-after-untyped and fun-return-local on local lists ([0205948](https://github.com/TGIANN/cfx-lua-ls/commit/0205948fd5616ee661c1dceef509f26ad1ccc18d))


### Bug Fixes

* **build:** watch rebuilds what another file breaks; settings from the nearest .luarc.json ([7e669bd](https://github.com/TGIANN/cfx-lua-ls/commit/7e669bd223a0d6133bbd86cf11e29bd8640b040a))
* FiveM callback types checked against docs.fivem.net; contextual reassignment only in .tlua ([c27bade](https://github.com/TGIANN/cfx-lua-ls/commit/c27badeb19e2d6aedd4f60c69da18b7f34ea2a7b))
* **ide:** a .tlua written next to an indexed .lua takes its place, and gives it back when deleted ([0b5e815](https://github.com/TGIANN/cfx-lua-ls/commit/0b5e8153d32aab95ce5f5f09e4a6d389f574e64c))
* **ide:** field checks as LuaLS gives them ([ce8b84c](https://github.com/TGIANN/cfx-lua-ls/commit/ce8b84cf911a317270138239d36a76fd5e5e581e))
* **ide:** flow budget per read and per check, results cut short not cached, flow-budget notice (G4) ([b85ba03](https://github.com/TGIANN/cfx-lua-ls/commit/b85ba0325365be56b9a48806a60681981ad15734))
* **ide:** generics of another file's functions bind as in LuaLS ([a4b658e](https://github.com/TGIANN/cfx-lua-ls/commit/a4b658ea39f55c84ea0bf0cf7857a909a1d50bdb))
* **ide:** inject-field on other files' classes (G7), inline callbacks as arguments; method overloads take the receiver as self; need-check-nil skips x.f = v outside strict ([5deb7fe](https://github.com/TGIANN/cfx-lua-ls/commit/5deb7fe89274ce5551919a23a37d520a19cc0edc))
* **ide:** need-check-nil tests siblings only of one call's values; tests for .tlua need-check-nil and inject-field; G7 evidence ([9a090a8](https://github.com/TGIANN/cfx-lua-ls/commit/9a090a8ea8923d4f20c098066cbe1595b3406b2b))
* **ide:** type definition and hover read the editor's tree, never the field path; tests for composite and dotted type names ([c4e3d0a](https://github.com/TGIANN/cfx-lua-ls/commit/c4e3d0a7b9913c84215baaa440003153a649d42f))
* **syntax:** keep comments above .tlua type statements, read separator-less members after an optional type ([23df853](https://github.com/TGIANN/cfx-lua-ls/commit/23df8538293a7999cb46352a608d85c5b603576b))
* **tlua:** event names held in locals, declaration-conflict, declared classes seen by senders ([3d33c24](https://github.com/TGIANN/cfx-lua-ls/commit/3d33c24e9c624f03df25546cc83fe985e91dd23c))


### Performance

* **ide:** plain .lua skips the .tlua tree walks; the gate types return lists too ([8cea641](https://github.com/TGIANN/cfx-lua-ls/commit/8cea641ec6f1255fe43ebd28624f8b47c7fca48d))
* **lsp:** a global lookup reads only the files that define it; docs: the slow opens measured and fixed ([1a34a2a](https://github.com/TGIANN/cfx-lua-ls/commit/1a34a2a6f0564c8ecd2b928baae28c69aba3e35c))

## [1.17.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.16.1...v1.17.0) (2026-12-12)


### New Features

* **lint:** report client state bag writes that sv_stateBagStrictMode drops ([0a0acfb](https://github.com/TGIANN/cfx-lua-ls/commit/0a0acfb6b9923e985651946fbe0c51c7a924eea8))


### Bug Fixes

* **library:** type the lists natives return where their docs lay them out ([6e79ebe](https://github.com/TGIANN/cfx-lua-ls/commit/6e79ebe6cb65246a0753bbe2b146f8cc92edc5b3))
* **lint:** a shared file's call to a function one side defines and the other types as a class field is not checked against either ([d53f38d](https://github.com/TGIANN/cfx-lua-ls/commit/d53f38da543486f52935b1ad5c9850ff9b1a8e6f))
* **lint:** ox/keybind skips a key read in a loop that runs every frame anyway ([d9705e6](https://github.com/TGIANN/cfx-lua-ls/commit/d9705e63c01c38c7eb2a1e9bb15605836682113e))
* **lint:** parameters of an empty function in a ---[@meta](https://github.com/meta) file are not unused, as in LuaLS ([b6fa228](https://github.com/TGIANN/cfx-lua-ls/commit/b6fa2282d3d0893d37c82e1ecd8757cd9440d87c))
* **lsp:** completion and hover of a class whose fields each side declares apart show the asking side's ([d2b5fbb](https://github.com/TGIANN/cfx-lua-ls/commit/d2b5fbbdf217c7acf4e5339a68d9721fe392a5d5))
* **manifest:** a module a resource loads from files has the imports of its shared scripts ([e8cf4a5](https://github.com/TGIANN/cfx-lua-ls/commit/e8cf4a5029ef27e431f8be99bbc09e737b5d3e6a))
* **ox_lib:** type the cache fields ox_lib sets with cache:set ([ccb83d5](https://github.com/TGIANN/cfx-lua-ls/commit/ccb83d5ef796127ac3aafffeaccdf2c9b315b81d))
* **ox_lib:** Zones is a global ox_lib defines once lib.zones loads ([dd1179a](https://github.com/TGIANN/cfx-lua-ls/commit/dd1179a7962dad7ab3124c23fee04dc79024e89a))
* **types:** a method a parent class's file writes types the call too ([144b4f4](https://github.com/TGIANN/cfx-lua-ls/commit/144b4f43f9c4701875849ac2ca44b4635038ede8))
* **types:** a method other files write on a class types its call on any value of the class ([fcdd371](https://github.com/TGIANN/cfx-lua-ls/commit/fcdd371be1c5bda968af19e064c359fdf3f34f3b))
* **types:** a method's overload that names self first types the next parameter ([134efd8](https://github.com/TGIANN/cfx-lua-ls/commit/134efd86796a494f17909c9389a32e702d6b959e))
* **types:** calls to ---[@field](https://github.com/field) functions of a table filled at run time, by the calling side ([0c1e246](https://github.com/TGIANN/cfx-lua-ls/commit/0c1e2468eee3223e294b4ba4dc75775843f65725))
* **types:** fields of globals other files set to literals ([7b2f070](https://github.com/TGIANN/cfx-lua-ls/commit/7b2f070ed1803b511bfa1a7e200d531c3b407fed))
* **types:** global fields typed by their declared type or a library call, and a false written in a branch stays false ([a3d49ec](https://github.com/TGIANN/cfx-lua-ls/commit/a3d49ec4691d7b7412c6dbc8bdc1e650af0cb13b))
* **types:** read members of a class put on a field (self.Functions = {}) ([baf299b](https://github.com/TGIANN/cfx-lua-ls/commit/baf299b7754252bef8fb170c9dbcaa7b39863e43))
* **types:** read returns of functions on a global table another file defines ([631be33](https://github.com/TGIANN/cfx-lua-ls/commit/631be33d005caa3f36b98088caad6c6446e5e2e1))
* **types:** source read in an event handler is the sender's integer id ([5ad498a](https://github.com/TGIANN/cfx-lua-ls/commit/5ad498a89fade9c545ceb20680c900899a5c7fc7))
* **types:** true|false reads as boolean, and only a written false stays a literal ([844f56c](https://github.com/TGIANN/cfx-lua-ls/commit/844f56c41e7da30435efcab1da67b329829d3dc0))
* **types:** type globals another file declares with ---[@type](https://github.com/type) ([2fc5e65](https://github.com/TGIANN/cfx-lua-ls/commit/2fc5e653c7ee36c79b55c14c799f4cb522e4a6c2))
* **types:** type loop variables of an iterator a call's known returns give ([5880402](https://github.com/TGIANN/cfx-lua-ls/commit/5880402b95aa2a520dfc86d93cb85554e7ab112c))
* **types:** type loop variables of pairs(x or {}) from x ([4d2ce44](https://github.com/TGIANN/cfx-lua-ls/commit/4d2ce44d2cc6aab5c27c53e2f2e07ec411297036))
* **types:** what every branch of an if leaves holds after it ([f19aae7](https://github.com/TGIANN/cfx-lua-ls/commit/f19aae71bd50c084dec158d1cc46e66f30b9243c))


### Code Refactoring

* **types:** boolean literals of global fields stay boolean in the index ([28b415c](https://github.com/TGIANN/cfx-lua-ls/commit/28b415cdd36918403bcd059e37dbdf229d06c02b))

## [1.16.1](https://github.com/TGIANN/cfx-lua-ls/compare/v1.16.0...v1.16.1) (2026-12-09)


### Bug Fixes

* **vscode:** send the Lua.cfx settings to the server ([8863e7f](https://github.com/TGIANN/cfx-lua-ls/commit/8863e7f1914077cebe7d9ef92b8732ba62554956))

## [1.16.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.15.1...v1.16.0) (2026-12-09)


### New Features

* **cfx.strict:** a local table built from named fields that nothing else extends is closed ([be78d04](https://github.com/TGIANN/cfx-lua-ls/commit/be78d0445750292cc3cf8d402c69c8c843a2897b))
* **cfx.strict:** a value that may be nil is checked as an operand and a call that may give nil where its result is used; missing-return knows exhaustive literal if chains ([b5f66f4](https://github.com/TGIANN/cfx-lua-ls/commit/b5f66f468fafa666d99d566a3a0ef3d30fe9a019))
* fivem/unknown-column reports a misspelt column of a table the workspace's .sql files create or alter ([34fcafc](https://github.com/TGIANN/cfx-lua-ls/commit/34fcafc5114aec9ab1f384c4b5831b097ad7a1cf))
* fivem/unknown-state-key reports a misspelt state bag key ([f568d9f](https://github.com/TGIANN/cfx-lua-ls/commit/f568d9fd886cfd88b4a5ea61f5d0144f222179ed))
* infer type guards from one-return functions of any file ([2b18cd5](https://github.com/TGIANN/cfx-lua-ls/commit/2b18cd53235b87f62917e785c9e8b1d79e619a49))
* Lua library calls check their argument types, generics bound by the other arguments; with cfx.strict a closure reads an upvalue as every write it cannot follow ([d693862](https://github.com/TGIANN/cfx-lua-ls/commit/d6938623c34120f8906aa39629e25111b4aa5ef4))
* type string method calls from Lua's string library; string.find / match values narrow together ([b4d0a1f](https://github.com/TGIANN/cfx-lua-ls/commit/b4d0a1f14a1b5c3c5266487dd4f4990b49e84afd))
* type/and-falsy-or reports 'c and nil or b', which is always b ([cc0a60d](https://github.com/TGIANN/cfx-lua-ls/commit/cc0a60d21380ae4362124018cbd3192fe065d928))
* type/bad-operand reports operands Lua raises an error on; fields narrow by truthiness tests and locals by type tests left of or ([95272d0](https://github.com/TGIANN/cfx-lua-ls/commit/95272d010ea0d85ba21f57ff26ff7860fc8c1384))
* type/format-argument checks string.format values against a literal format ([8bc4ec8](https://github.com/TGIANN/cfx-lua-ls/commit/8bc4ec848e267aa44f8a9c3ed25740cb883a4aa6))
* undefined-field knows vector swizzles; contract-typed values include locals set once from a literal or a documented call ([f4fb029](https://github.com/TGIANN/cfx-lua-ls/commit/f4fb02937f5e325074780c777601e63a9620639f))
* unreachable-code after a bare error() or os.exit() call ([a409d18](https://github.com/TGIANN/cfx-lua-ls/commit/a409d1893fdf1b874d98913697bf8c75ea5ad3fa))


### Bug Fixes

* a long-string literal that is no number is still reported for a library number parameter, and the message names the argument's own type ([dd50522](https://github.com/TGIANN/cfx-lua-ls/commit/dd50522f793f7ae41867a5f86a48f89ffb242b2c))
* a string a library function takes as a number follows Lua's grammar: hexadecimal counts, inf and nan do not ([03cbe2d](https://github.com/TGIANN/cfx-lua-ls/commit/03cbe2d2116a3c818e5d1c7509a23b7203feecfb))
* by default a string counts as the number a Lua library function takes, also in a union, and binds no generic outside its bound ([94a5e63](https://github.com/TGIANN/cfx-lua-ls/commit/94a5e63b06fc3f7374a6e55627892db66df7f70a))
* **fivem/unknown-column:** ALTER [ONLINE|IGNORE] TABLE [IF EXISTS] read word by word, any blanks between ([b87b1b4](https://github.com/TGIANN/cfx-lua-ls/commit/b87b1b41828b656234760717fa59c5f2d58a1087))
* **fivem/unknown-column:** ALTER TABLE in any letter case, IF EXISTS, and a clause read by its first word, not a word of its COMMENT ([a29a2e5](https://github.com/TGIANN/cfx-lua-ls/commit/a29a2e535ec53830209c0d59be6025805007639d))
* **fivem/unknown-column:** columns RENAME COLUMN, CHANGE and ADD (...) give, and those a Lua file's SQL string adds at run time, count ([f6186c3](https://github.com/TGIANN/cfx-lua-ls/commit/f6186c39810768c8806c3530fbff27df0fde98d3))
* **fivem/unknown-state-key:** a key written by a name is never offered as the key meant ([f7f4b17](https://github.com/TGIANN/cfx-lua-ls/commit/f7f4b1716efee702202fc7ee35e213cd53777ada))
* **fivem/unknown-state-key:** a key written by a name may be any name-like string of the workspace or start as a built key does, read from an index, not from the writer's files on disk; a bag in a variable or behind a nested JavaScript call counts ([d556f99](https://github.com/TGIANN/cfx-lua-ls/commit/d556f99e0b1abbb5dc4b57c0436ea6b191e203b7))
* **fivem/unknown-state-key:** a key written by a name stands for the strings its resource holds, on that kind of bag only, in place of silencing the rule everywhere ([9cad135](https://github.com/TGIANN/cfx-lua-ls/commit/9cad13540d65c459125d6f5aa1336990edc7bb31))
* **fivem/unknown-state-key:** a local's declared bag decides its kind before its name; a replicated flag on a bag of unknown kind opens every kind ([75c4652](https://github.com/TGIANN/cfx-lua-ls/commit/75c4652df8da7ef69f851855ebb2141da32fd6dc))
* **fivem/unknown-state-key:** every JavaScript script's names and long strings count as names a key written by a name may take; JavaScript names kept in a set ([650f5fc](https://github.com/TGIANN/cfx-lua-ls/commit/650f5fc7e5c7661c7ec3830c8d04263a007cb4ca))
* **fivem/unknown-state-key:** keys set through a local bag, a replicated set, or JavaScript count; a key set by a name leaves the rule silent ([dd773ec](https://github.com/TGIANN/cfx-lua-ls/commit/dd773ec7b1d6df9af3aec44066e002ca06355c48))
* **fivem/unknown-state-key:** only a bag's own signs (a replicated flag, the state of an Entity or Player handle) open a kind of bag; a table named state opens none ([1975ef0](https://github.com/TGIANN/cfx-lua-ls/commit/1975ef01567ac82a1ad9e1fb24db96f28553f75d))
* hover of a database row lists its columns once, not again as unknown fields ([9fbd897](https://github.com/TGIANN/cfx-lua-ls/commit/9fbd897f1ed6266e3af0141254d7d359db80c038))
* hover of a database row lists the workspace's typed columns and the fields the file writes, in place of the file's unknown reads ([7e158dc](https://github.com/TGIANN/cfx-lua-ls/commit/7e158dc866c2ae661baf5a36563ea647dbe411c1))
* hover of a database row takes its columns from the workspace as a type, also for a row a loop walks and a table of more than eight columns, in place of re-reading the shown text ([88b330f](https://github.com/TGIANN/cfx-lua-ls/commit/88b330f3566935a767e0f0473f72ac70f4d5f5b1))
* **hover:** a database row reached through its list (rows[1], a loop's row) lists its columns, followed as completion follows it ([5300617](https://github.com/TGIANN/cfx-lua-ls/commit/5300617752ad7e3d37754c255831607f16133edd))
* one sign at most in a number string; ALTER with both ONLINE and IGNORE, WAIT n and NOWAIT ([de39deb](https://github.com/TGIANN/cfx-lua-ls/commit/de39debbacfc9fb7b85faeba43e08eddd1adac64))
* one undefined-field per field when the file and workspace passes both report it; closed keys listed once ([625c876](https://github.com/TGIANN/cfx-lua-ls/commit/625c87658b8f85c5146766118f7541bcc42a501d))
* strict closures ignore untyped and declared writes; string-to-number library args strict-only; os.date literal format narrowing ([e174a95](https://github.com/TGIANN/cfx-lua-ls/commit/e174a95622f464152c9603e05e4e79b0258385db))
* with cfx.strict a typo in a nested field of a closed local table is reported again ([2390ede](https://github.com/TGIANN/cfx-lua-ls/commit/2390edef340c388877c509fd75054f939cfb0c24))
* with cfx.strict the file's pass alone reports a field of a closed local table, in place of dropping the workspace's copy after the merge ([3e40889](https://github.com/TGIANN/cfx-lua-ls/commit/3e408893fb594c73da593d5f4edf7a1b8c1da616))


### Performance

* find a token by binary search per tree level; rowan's token_at_offset scanned every top-level statement, making type flow quadratic in long files ([ce0973b](https://github.com/TGIANN/cfx-lua-ls/commit/ce0973b2ea0a5543d3d81372e1e563c5445656cb))
* the JavaScript state key scan looks at most 256 bytes around each match, staying linear on minified files ([ec91389](https://github.com/TGIANN/cfx-lua-ls/commit/ec913894b3ad8fff171b41abff406c7351dc0f10))

## [1.15.1](https://github.com/TGIANN/cfx-lua-ls/compare/v1.15.0...v1.15.1) (2026-12-08)


### Bug Fixes

* a length reaches its comparison or local through and / or, and a write in a loop around the use counts ([26fc906](https://github.com/TGIANN/cfx-lua-ls/commit/26fc90669e7956ea672b98a60651e7c63b7d43e3))
* a length tests the list only inside a comparison, a length local counts while unwritten before the test, and Lua strings decode \z and \u{} ([df01cf2](https://github.com/TGIANN/cfx-lua-ls/commit/df01cf20b4c398ee0d28abde8d56062a8a88f063))
* query comments are read in the string's value, and the first-row check matches the list by its declaration and tests only compared lengths ([6cf84e5](https://github.com/TGIANN/cfx-lua-ls/commit/6cf84e52f3fa99f2743ccc3c5e9e2180bb71f20c))

## [1.15.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.14.0...v1.15.0) (2026-12-08)


### New Features

* callback results reach the result function of lib.callback, ESX.TriggerServerCallback and QBCore.Functions.TriggerCallback, typed from what the handler returns or hands to cb ([c558706](https://github.com/TGIANN/cfx-lua-ls/commit/c55870664f1743e2fceee4534c28a166f3b21f9c))
* **cfx.strict:** `pcall(f)`'s second value is `R|string` until `ok` is tested; union fields on basic members ([fe996a2](https://github.com/TGIANN/cfx-lua-ls/commit/fe996a2d06a4f5739b899e16de4b187e31c25015))
* **config:** `cfx.noUncheckedIndexedAccess`, `local v = map[k]` may be nil (TypeScript's `noUncheckedIndexedAccess`) ([1325b68](https://github.com/TGIANN/cfx-lua-ls/commit/1325b68b34178a16749ac4cf4490d1fbeafed7b8))
* esx/unchecked-player and tgiann/unchecked-player, sharing the qb player-getter check ([1691daf](https://github.com/TGIANN/cfx-lua-ls/commit/1691daf4390dd9752003fc8506aa03ca57fa9f07))
* **fivem/event-argument-type:** a name a doc types, sent where no handler takes any of its kinds ([1ff02b5](https://github.com/TGIANN/cfx-lua-ls/commit/1ff02b5751dd9876f7d9d3a0b06f0bd58800c640))
* **fivem/event-argument-type:** table shapes, fields a sent table lacks or the handler's type does not have ([cbe5dab](https://github.com/TGIANN/cfx-lua-ls/commit/cbe5dab13e6b24edab14537a97c80158b3eae82a))
* fivem/unknown-event, a trigger whose handler is registered only in other letter case or without stray quotes ([74a8bf7](https://github.com/TGIANN/cfx-lua-ls/commit/74a8bf74237fafef9b39851aeddb3630802cd2a0))
* **fivem:** `fivem/nui-callback-field` and `fivem/nui-callback-reply`, a NUI callback's data and reply against the page's requests ([c8412ac](https://github.com/TGIANN/cfx-lua-ls/commit/c8412ac2f16e7ca7e764193932e1d22649d513ec))
* **fivem:** fivem/event-argument-field also checks a callback handler's fields against the tables its waits send ([f190ceb](https://github.com/TGIANN/cfx-lua-ls/commit/f190ceb12d3e85f307a62f1a526ee070d3794d74))
* **fivem:** fivem/event-argument-field, a handler's field read that no trigger of the event sends ([c4de92f](https://github.com/TGIANN/cfx-lua-ls/commit/c4de92f774da69e11ed4346371386dc0871b1ba9))
* **fivem:** fivem/handle-kind, a ped, vehicle or object handle passed to a native parameter of another kind ([a4b6bbf](https://github.com/TGIANN/cfx-lua-ls/commit/a4b6bbf9d75377266068ea49c6f58bd1fa36cb53))
* **fivem:** fivem/sql-parameter-count, a literal query's ? placeholders against the values list ([0883ed6](https://github.com/TGIANN/cfx-lua-ls/commit/0883ed6aa443f5803278814087355f0f49e5aced))
* **fivem:** NUI contract against the page's TypeScript (`fivem/nui-message-unhandled`, `fivem/nui-message-type`, `fivem/nui-callback-uncalled`) ([f101640](https://github.com/TGIANN/cfx-lua-ls/commit/f10164071b090bc7f784f7b404e6506627f8ab87))
* **fivem:** NUI pages in JavaScript and fivem-nui-react-lib's hooks (nameArg, imported, otherRequests in nuiPages) ([3fdc254](https://github.com/TGIANN/cfx-lua-ls/commit/3fdc254edf4ff729b51c9878233ea3e2670f00a4))
* **inject-field:** with `type.checkTableShape` (`cfx.strict`), a table constructor given for classes with a field none of them has ([ad16021](https://github.com/TGIANN/cfx-lua-ls/commit/ad160212269d8ab50a49e40cbd3e78e4a27e87c7))
* **lsp:** "Generate doc comment" on an undocumented function, typed from the file ([0648b8d](https://github.com/TGIANN/cfx-lua-ls/commit/0648b8d6b3412b3f7da27834442c7cf9931f9c5e))
* **lsp:** editor-only suggestions for `need-check-nil`, `inject-field` and `param-type-mismatch` ([e12b859](https://github.com/TGIANN/cfx-lua-ls/commit/e12b859487ad63adb30587085815cef24660670e))
* **lsp:** NUI action, callback and data field completion, hover and go-to-definition from the page's TypeScript ([822591f](https://github.com/TGIANN/cfx-lua-ls/commit/822591ff4ca653843761d3ec216e054e12cfbeff))
* **lsp:** suggestions for `undefined-field` (`---[@field](https://github.com/field) f any`) and `assign-type-mismatch` (`---[@cast](https://github.com/cast) x T`) ([828da59](https://github.com/TGIANN/cfx-lua-ls/commit/828da59aa4211feb3b15add2b961f45f9b5f16f8))
* **missing-parameter, redundant-parameter:** `exports.res:f()` against the function the export registers ([ca02c2e](https://github.com/TGIANN/cfx-lua-ls/commit/ca02c2ead74527aa4e38cc71930dfceb7a1922e5))
* MySQL.query.await rows typed from .sql tables; for-in loop values over ipairs/pairs take the table's element; insert/update results are numbers in strict ([b88eca8](https://github.com/TGIANN/cfx-lua-ls/commit/b88eca88372398b273fe079558bf9f0fa26dc0ed))
* MySQL.scalar.await takes the type of the column its query selects, nil with cfx.strict unless it counts ([2432818](https://github.com/TGIANN/cfx-lua-ls/commit/2432818d544d9260bef15800e2dc84ae8160c293))
* MySQL.single.await rows complete and hover their columns, typed from the CREATE TABLE of the workspace's .sql files ([83dd5be](https://github.com/TGIANN/cfx-lua-ls/commit/83dd5bea2b95ba97bcf81542e4dcb6871cd9fade))
* **need-check-nil:** `local v, err = f()` paired by `f`'s own returns ([32d8d96](https://github.com/TGIANN/cfx-lua-ls/commit/32d8d961436f1c293b3b1b6c995ac62bbba15006))
* **need-check-nil:** a local set from a call whose `---[@return](https://github.com/return)` may give nil (`io.open`, `tonumber`) ([c6d5aa6](https://github.com/TGIANN/cfx-lua-ls/commit/c6d5aa6e2026ad9991d6cfc26c8682c65e5a41ef))
* **need-check-nil:** later names of a call (`local ok, v = f()`), and tests inside `and` / `or` ([3fc7d64](https://github.com/TGIANN/cfx-lua-ls/commit/3fc7d64a43d8e54a56ffd901ef0bafe38c20dcde))
* **need-check-nil:** pair another file's returns by its signatures (`---[@return](https://github.com/return) true, T` + `---[@overload](https://github.com/overload) fun(): false, nil`) ([63ae990](https://github.com/TGIANN/cfx-lua-ls/commit/63ae990b6b3887ebeeedd7c97d2ebf74c30b58a0))
* **nui:** a type a page or export file imports under another name reads as the declared one ([9430483](https://github.com/TGIANN/cfx-lua-ls/commit/94304835d694428b9c6c441a657b54cdb54b3bd6))
* **param-type-mismatch:** `pcall(f, a)` / `xpcall(f, h, a)` arguments against `f`'s parameters; fix optional parameters under nil checks ([1274746](https://github.com/TGIANN/cfx-lua-ls/commit/1274746ebfd10a71a24c8a236745f129340bd570))
* **param-type-mismatch:** a documented function passed for a `fun(...)` parameter is held to that shape ([74684e3](https://github.com/TGIANN/cfx-lua-ls/commit/74684e3a003695c84a4419e560e48db257c37547))
* strict MySQL.single.await rows may be nil (oxmysql plugin, aggregate-only queries exempt) and a Generate class code action on table constructors ([7cee0f4](https://github.com/TGIANN/cfx-lua-ls/commit/7cee0f47654a407291f13230526c33eae19e62e5))
* the first-row check and row typing read [[...]] queries, a row taken straight from the call and a length kept in a local ([f1364d6](https://github.com/TGIANN/cfx-lua-ls/commit/f1364d6c36d10e555941cd129587d2ee2a82ed69))
* **type/no-overlap:** a comparison that can never hold (`kind == 'bike'` for `---[@param](https://github.com/param) kind 'car'|'boat'`, `type(x) == 'tabel'`) ([ec01e1b](https://github.com/TGIANN/cfx-lua-ls/commit/ec01e1be3cce22c5438bdbb82db03a93810283c6))
* **type/no-overlap:** a value an earlier test already ruled out (`elseif kind == 'car'` after `if kind == 'car'`) ([8221c66](https://github.com/TGIANN/cfx-lua-ls/commit/8221c66e7c97bf70e5fd7e7f63b4a5e201c8f465))
* **type:** excess constructor fields for other files' classes; `noUncheckedIndexedAccess` for `map[k].x` and `v = map[k]` ([c1c47fe](https://github.com/TGIANN/cfx-lua-ls/commit/c1c47fe1d6ac40517009d8ef6ed43dbf1e465397))
* **types:** a class on a table type gives its keys (`Wrap<K, V>: { [K]: V }`, `: T[]`, `: table<string, V>`, through subclasses) ([505cce5](https://github.com/TGIANN/cfx-lua-ls/commit/505cce53606c50dde386db87cbc36b19cc210f55))
* **types:** a comparison with a literal narrows both ways (`k == 'a'` false leaves `'b'|'c'`, every member tested leaves nothing) ([c4b9b82](https://github.com/TGIANN/cfx-lua-ls/commit/c4b9b82c22268c13347a365fa4b14a4d7193685a))
* **types:** fields of { a: T } shapes: undefined-field on reads, strict missing-fields on constructors ([1e2ffe3](https://github.com/TGIANN/cfx-lua-ls/commit/1e2ffe36a829683f4d6b951ce6defe6726d6010b))
* **types:** names and fields a doc types are checked against the declared type when none of their members fits ([ad48b1e](https://github.com/TGIANN/cfx-lua-ls/commit/ad48b1e62c8dc33c38c3193bc11740a2911edafa))
* **types:** strict mode infers the return of another file's function without ---[@return](https://github.com/return) from its plain returns ([c854c26](https://github.com/TGIANN/cfx-lua-ls/commit/c854c26fe153459b36b0c922b877a59d05aaffaf))
* **types:** strict mode narrows a union on a truthy discriminant field and in and/or chains ([b2b3ac4](https://github.com/TGIANN/cfx-lua-ls/commit/b2b3ac4131bc353f0da39033cccd799ef0319b3a))
* **undefined-field:** fields of numbers, booleans and strings (`n:upper()` on a `number`), and with `cfx.strict` a field only some classes of a union have ([fee2208](https://github.com/TGIANN/cfx-lua-ls/commit/fee2208ee908be55595f512f24f1fe61cecb5fa1))
* with cfx.strict the first row of a SELECT list may be nil until the list or the row is tested ([9b980c0](https://github.com/TGIANN/cfx-lua-ls/commit/9b980c03178c02b82c7e2beca631fb32fb2990f7))
* **workspace:** an async TypeScript export's Promise&lt;T&gt; return reaches Lua as T ([255f0d8](https://github.com/TGIANN/cfx-lua-ls/commit/255f0d8d6db0dccb12d5d31fd680e9394699f91f))
* **workspace:** TypeScript exports' parameter and return types reach Lua callers, and `exports['my-res']:f()` calls are checked ([4ee85a9](https://github.com/TGIANN/cfx-lua-ls/commit/4ee85a9040c63b88e149822a053a584866ed6175))


### Bug Fixes

* a callback whose handler hands cb anything but a table or a literal gives no result type ([212960b](https://github.com/TGIANN/cfx-lua-ls/commit/212960b422c178b302a1d4eb9cfd132df9c95c0b))
* a length kept in a local counts by its declaration, and SQL comments are blanked before a query is read ([4a6ed4e](https://github.com/TGIANN/cfx-lua-ls/commit/4a6ed4eef2f74391b11ca6dafe7d6f8f0258cd7a))
* a tested index counts for a local copy too, and the first-row check skips upvalues, rewritten or shadowed lists and scans only after the query ([513ac3c](https://github.com/TGIANN/cfx-lua-ls/commit/513ac3cd232a6fabcd37e1483eab62019e002ba0))
* clippy, the length-local match keeps one guard call ([af30f67](https://github.com/TGIANN/cfx-lua-ls/commit/af30f673c3e5758e141a67b213658658f40be15b))
* **config:** the checks only TypeScript makes follow `cfx.strict` itself, not LuaLS's `type.weakNilCheck` / `type.checkTableShape` / `cfx.lualsCompat` ([385fc84](https://github.com/TGIANN/cfx-lua-ls/commit/385fc84fab76df2346c92d67970ca4ae6c354022))
* **fivem:** drop fivem/handle-kind, which repeated the native handle check; network ids and server ids join that check ([5e5f9c5](https://github.com/TGIANN/cfx-lua-ls/commit/5e5f9c5410c7c5513590799c59d9c5b5a8d89fa3))
* **fivem:** the oxmysql plugin says which calls are prepared (rawExecute too), handle-kind looks names up by position, a union of promises stays unread ([94c395d](https://github.com/TGIANN/cfx-lua-ls/commit/94c395d2010e97645fc3115c71baee483e51482d))
* Generate class names from the name token; MySQL.single aggregate check reads concatenated queries, top-level FROM only, HAVING not exempt ([e1f28e4](https://github.com/TGIANN/cfx-lua-ls/commit/e1f28e4ca119dd49a733ac19487af1d2dd59463d))
* keep .sql tables when item lists are read again, hide rows of unknown tables, key columns never nil, JSON columns any, stable table pick ([57ec98f](https://github.com/TGIANN/cfx-lua-ls/commit/57ec98f5523556beb3abc2207d35852bcdfcfacb))
* **lsp:** "Generate doc comment" below a leading `--` comment, keeps the first reading when the second does not line up; advertise `refactor.rewrite` and honour `context.only` ([611fc60](https://github.com/TGIANN/cfx-lua-ls/commit/611fc60bb3d76593976dc5d5adf5f8be5f3c1000))
* **need-check-nil:** pair a returned local set by a check that leaves otherwise (`if not m then return nil end ... return acc, m`) ([83b4a4c](https://github.com/TGIANN/cfx-lua-ls/commit/83b4a4cf36eea034773465dd3eac322e96e1d0bd))
* **tgiann:** unchecked-player counts a player given to tgiCore.* only (tgiann-lib v5 tgiLib.* return nil for a nil player) ([1b9bffe](https://github.com/TGIANN/cfx-lua-ls/commit/1b9bffec6a2ebe14078accddd9afa001d18a162b))
* **type:** holes in the new checks found on review ([0d9c825](https://github.com/TGIANN/cfx-lua-ls/commit/0d9c825b58cd3c87b555aba2e2de6ca1b8ef856d))
* **types:** `type(x) == 'table' or type(x) == 'string'` keeps each test's own members (`Foo|string`, not `table|string`); `local v, err = f()` tested by `err` is left to `cfx.strict` ([146045c](https://github.com/TGIANN/cfx-lua-ls/commit/146045cd107c73395e51380896bb69547ea1aaeb))
* **types:** `x?.f` true narrows `x` as `x and x.f` does ([e70f251](https://github.com/TGIANN/cfx-lua-ls/commit/e70f25195ccd5bacf11a7f4abb6e5084e5d1dda6))
* **types:** a library alias returns what the function it names returns (`vec3(...)` is a `vector3`, not nil) ([5f828ca](https://github.com/TGIANN/cfx-lua-ls/commit/5f828cadf16100ea037a40c0f0f37473c1a4cf3e))
* **types:** a library function's `---[@overload](https://github.com/overload)`s pick what a call returns (`vector(x, y, z)` and `vec(x, y, z)` are `vector3`, not `number`) ([8248d0c](https://github.com/TGIANN/cfx-lua-ls/commit/8248d0c8ceffc052b9294a4ef9bee9927b29e4f2))
* **workspace:** a misspelt field of a local inside a function is checked by its first value (an export's or callback's table in a thread) ([590f519](https://github.com/TGIANN/cfx-lua-ls/commit/590f5199e370737ad0c1927078fecb11bc339735))
* **workspace:** a TypeScript export's type its file imports from a package stays unchecked, and a value made by a call is not read as a signature ([8c9c9ce](https://github.com/TGIANN/cfx-lua-ls/commit/8c9c9ce735d4c7844294560f4b2320aac3aea523))


### Code Refactoring

* **plugins:** NUI page library from the `nuiPages` plugin key (built in: `fivem-nui-react`), refresh TS exports when the page shares the resource root ([77563b7](https://github.com/TGIANN/cfx-lua-ls/commit/77563b7456f0911257061cf12a354e97bc5b0668))

## [1.14.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.13.0...v1.14.0) (2026-12-07)


### New Features

* callbacks typed across sides (lib.callback.await gets the handler's return; ox, ESX and QBCore callback arguments checked against the handler) ([aa87cb9](https://github.com/TGIANN/cfx-lua-ls/commit/aa87cb9cdb6479b487deee74c0f6c7ec0ff2e14e))
* **cli:** check --strict (cfx.strict, warnings fail), --coverage and --min-coverage (share of locals with a known type) ([713e625](https://github.com/TGIANN/cfx-lua-ls/commit/713e6259a26cc4ba18d0c058b481e168d1a438c5))
* **lint:** a misspelt field on an undocumented table of the resource (Config.Itmes for Items), with a quick fix ([79e4fa0](https://github.com/TGIANN/cfx-lua-ls/commit/79e4fa00d47b8b074868595c4d9f24512127ea90))
* **lint:** a native given a handle of another kind (a ped for a player, a vehicle for a ped), kinds from docs.fivem.net ([1526b89](https://github.com/TGIANN/cfx-lua-ls/commit/1526b89387ff96b44d927da873af0887863d7666))
* **lint:** did you mean and a quick fix for any misspelt doc type, declared classes, aliases and enums included ([7805b0c](https://github.com/TGIANN/cfx-lua-ls/commit/7805b0c61224edfcd74780b6857ff6bb9078e753))
* **types:** a callback waited for has the ---[@return](https://github.com/return) types its handlers document; check --strict --coverage keeps the strict level ([021b2c6](https://github.com/TGIANN/cfx-lua-ls/commit/021b2c69d9d5dd1977e9a72e63c12b1a5782871b))
* **types:** a loop that ends only once a local is set narrows it, whatever the loop writes ([f6442ba](https://github.com/TGIANN/cfx-lua-ls/commit/f6442babb1a7e1f57d800b4dc9854645593e8a94))
* **types:** a test kept in a local narrows what it tests (local ok = x ~= nil; if not ok then return end) ([a9f3a2f](https://github.com/TGIANN/cfx-lua-ls/commit/a9f3a2fc09ca3f624debc49c7cf43df3a03a7a54))
* **types:** what a documented function of another file or an export returns reaches the caller ([1312b74](https://github.com/TGIANN/cfx-lua-ls/commit/1312b74895cebbd99ca99d5edce48d499e5b53e0))


### Bug Fixes

* **lint:** a QBCore callback waited for without its result function (TriggerCallback(name, ...)) is checked from the argument after the name ([6f590df](https://github.com/TGIANN/cfx-lua-ls/commit/6f590df7f8c69414b6d021d225fe709025812656))
* **lint:** fivem/unknown-item checks tgiann-lib's player methods (xPlayer:addItem, removeItem, getItemByName, search); itemMethods takes "colon": true ([a165024](https://github.com/TGIANN/cfx-lua-ls/commit/a1650244bf3068f95edf0f8b2e795e65addb99a5))
* **lint:** no misspelt-field hint on a table filled by a computed key, a metatable or a function it is handed to ([bf41dd8](https://github.com/TGIANN/cfx-lua-ls/commit/bf41dd88a962b0d8b8d360efa939abe58be825d0))
* **ox_lib:** ox/raycast leaves the synchronous probe alone; ox/request-asset skips a loop that does more than request and wait ([01cf262](https://github.com/TGIANN/cfx-lua-ls/commit/01cf2621490d0c9a4f29f4d84ef42fa82129921d))
* **types,lint:** a kept test goes stale when a loop rewrites what it tests; a table filled through self[k] = v in its method is not closed ([e4bea77](https://github.com/TGIANN/cfx-lua-ls/commit/e4bea7727a1238204360642da7e51e2e86162664))


### Performance

* **completion:** fuzzy match without allocating, library names sorted once, only the items shown are built ([042fd6b](https://github.com/TGIANN/cfx-lua-ls/commit/042fd6b78c378cb3abcde494984cd360391675dd))
* **hover:** a local's literal values are worked out once per local and depth (s = s .. x written many times took seconds) ([6ecb522](https://github.com/TGIANN/cfx-lua-ls/commit/6ecb52215c2b130a2ee0f5a6fdb5bc6ee67bb298))
* **lint:** native handle checks look up the handle facts first and remember the file's own globals (check back to its speed before them) ([0dd4f51](https://github.com/TGIANN/cfx-lua-ls/commit/0dd4f51284eeeefcf0cc682fa684232310ad4e1d))
* **references:** a `_G.x` field compares the global names with the file's text, not a slice of the tree per name ([0925771](https://github.com/TGIANN/cfx-lua-ls/commit/092577174b890f85b91391d57f7be7621d15e37d))

## [1.13.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.12.0...v1.13.0) (2026-12-06)


### New Features

* **lint:** fivem/unloaded-global, a global defined only in a file no script list of the manifest loads ([ca342ce](https://github.com/TGIANN/cfx-lua-ls/commit/ca342ce4c5d4a863353a9838edddf2736948c022))
* native facts from docs.fivem.net, weekly native refresh, stricter types ([a399278](https://github.com/TGIANN/cfx-lua-ls/commit/a39927826e1c7a58b9ec4c7062e119c5d6c2f0b6))
* **tgiann:** tgiLib item and model calls (tgiann-lib v5 name) next to tgiCore ([1b310cb](https://github.com/TGIANN/cfx-lua-ls/commit/1b310cb6e1e30a87537b9364e60ed7ee0b88e5c4))


### Bug Fixes

* **ide:** a doc tag's description is a comment token, so the editor grammar no longer colours an apostrophe in it as a string ([a4b0d6f](https://github.com/TGIANN/cfx-lua-ls/commit/a4b0d6f2b164fe1bc9c0ef48b1bd35b83f09e52d))
* **ide:** the table a function M.f() is stored in is a variable token, so the editor grammar no longer colours it as the function name ([de56677](https://github.com/TGIANN/cfx-lua-ls/commit/de56677f546730df2879c8e523234601320ea503))
* **lint:** unreachable-code stops at a label, which a goto reaches ([4fec77b](https://github.com/TGIANN/cfx-lua-ls/commit/4fec77b3d8163bd971e07bd2efa3830d0446e8df))
* **plugins:** fivem/missing-translation also reads a t and its wrappers imported from another resource (@tgiann-lib/lib/lang.lua) ([1f860a4](https://github.com/TGIANN/cfx-lua-ls/commit/1f860a4b25d64b4fa48281df32946b5b806a47e2))
* **plugins:** ox/add-command only in server files that do not use lib.addCommand (it is server only) ([304d499](https://github.com/TGIANN/cfx-lua-ls/commit/304d499c142474ff81225b6355bfdbead8b3ef5c))


### Performance

* **plugins:** an imported file named without a glob is looked up directly, not matched against every file of its resource ([3d93eb3](https://github.com/TGIANN/cfx-lua-ls/commit/3d93eb3eb30267015151adfc581ab74a7cb68a3a))

## [1.12.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.11.0...v1.12.0) (2026-12-04)


### New Features

* **plugins:** JSON plugins name item list files (itemLists: a JSON key path, a returned or assigned Lua table), read from the workspace and, for Lua, as you type ([88942d0](https://github.com/TGIANN/cfx-lua-ls/commit/88942d0887b9ddc492fb3a285e302218d20437ae))


### Bug Fixes

* **plugins:** an empty itemLists table turns the item check off; a rescan after a manifest change keeps the JSON plugins ([a1fb31a](https://github.com/TGIANN/cfx-lua-ls/commit/a1fb31a7becc1af304558c9cdb9d002852aa05cf))


### Performance

* **plugins:** item facts kept apart (item_facts hook), so the item index is rebuilt only when an item list changes, not on every locale edit ([ece40b9](https://github.com/TGIANN/cfx-lua-ls/commit/ece40b9b0eb7c704cf26012350ae11f0dc27cb11))

## [1.11.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.10.0...v1.11.0) (2026-12-04)


### New Features

* Zed editor support ([#22](https://github.com/TGIANN/cfx-lua-ls/issues/22)) ([9d8319f](https://github.com/TGIANN/cfx-lua-ls/commit/9d8319f3ddaa6d0317394a93be1e43ff6f9a089e))
* **zed:** own CfxLua language (tree-sitter-lua, the Lua extension's queries), so the Lua extension is not needed ([1c92225](https://github.com/TGIANN/cfx-lua-ls/commit/1c92225586d89dcd32a51ea288d6cef1382b519b))


### Bug Fixes

* **zed:** pass lsp settings and initialization options to the server; README names the Lua extension ([a28e7fe](https://github.com/TGIANN/cfx-lua-ls/commit/a28e7fe44f5bd46eb1c352c4a4ba911efd07c40a))

## [1.10.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.9.0...v1.10.0) (2026-12-04)


### New Features

* plugins, each library's knowledge in its own plugin ([#23](https://github.com/TGIANN/cfx-lua-ls/issues/23)) ([8152e80](https://github.com/TGIANN/cfx-lua-ls/commit/8152e80fb05b34950ceb83814e38484ed1562c1a))

## [1.9.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.8.0...v1.9.0) (2026-12-04)


### New Features

* **lint:** fivem/load-order, a global still nil when a file's top-level code runs ([09cc182](https://github.com/TGIANN/cfx-lua-ls/commit/09cc1825b3697d35d1c1b58d35d66c81af820004))


### Bug Fixes

* **lint:** perf/runtime-load skips file loaders (chunk named [@path](https://github.com/path) or read with LoadResourceFile) ([9d1ce11](https://github.com/TGIANN/cfx-lua-ls/commit/9d1ce1178eb98a37311b23e54d0a177fe5b54139))
* **lsp:** load-order facts compared by names and order, so an edit that only moves code does not re-lint every open file ([19b26c0](https://github.com/TGIANN/cfx-lua-ls/commit/19b26c08ad8ac2c93c20d19da7164e04843c8ca7))

## [1.8.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.7.0...v1.8.0) (2026-12-04)


### New Features

* **lint:** ask about a missing addon resource for numbered model names ([daf6882](https://github.com/TGIANN/cfx-lua-ls/commit/daf68826532264575821ce3a2761bdba2d539b71))
* **lint:** check data_file paths and vehicles.meta models against the resource ([8ee5ed9](https://github.com/TGIANN/cfx-lua-ls/commit/8ee5ed9b980cbb7068c1c55fb9ae239e9cfc7caf))
* **lint:** check item names in inventory calls against the workspace's item lists ([18a971a](https://github.com/TGIANN/cfx-lua-ls/commit/18a971a9773707a2f45cc79366418785e79d8eea))
* **lint:** FiveM game references: controls, blips, markers, colours, radio stations, zones and key mappings ([a547281](https://github.com/TGIANN/cfx-lua-ls/commit/a547281df7fefae24be365ffde6c613f32073317))
* **lint:** read models in backticks, spawn helpers, model comparisons and config fields ([017eb02](https://github.com/TGIANN/cfx-lua-ls/commit/017eb02717c58913af71345578ebf8ca961edae8))
* **lint:** report translation keys one language of the resource lacks ([7a37d2b](https://github.com/TGIANN/cfx-lua-ls/commit/7a37d2bfb408d3475b3e79f07d290dd04e1ad6eb))
* **lint:** weapon, component, ammo and pickup names: hover, completion and fivem/unknown-weapon ([bcb2eeb](https://github.com/TGIANN/cfx-lua-ls/commit/bcb2eebcb809279d8ed5551f5f60fabdd70238ca))


### Bug Fixes

* **lint:** read reference ids by value, drop build-dependent radio indexes, radio and key mapping near misses as hints ([71dcc31](https://github.com/TGIANN/cfx-lua-ls/commit/71dcc31aef9201883581d6e5c4b5a387729b2d5b))
* **lsp:** hover and complete a number from its first digit ([095d02c](https://github.com/TGIANN/cfx-lua-ls/commit/095d02c27cc651a506d7d48c252861bbe1e1691f))
* **lsp:** keep a game reference hover off names that are not plain identifiers ([74edc5f](https://github.com/TGIANN/cfx-lua-ls/commit/74edc5f60469cdcafac470c0ee84166ed6f2b41f))
* **lsp:** leave true, false and nil to the grammar's constant colour ([d9d51c3](https://github.com/TGIANN/cfx-lua-ls/commit/d9d51c3d492bb8edf7949fc119216e8f2e601070))

## [1.7.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.6.1...v1.7.0) (2026-12-03)


### New Features

* **assets:** decode the coded float channels of ycd clips ([f31a1e0](https://github.com/TGIANN/cfx-lua-ls/commit/f31a1e00919e3409f2cb6dec37e5acf658009bf9))
* **lint:** check ESX, qb-core and own translation keys ([3404420](https://github.com/TGIANN/cfx-lua-ls/commit/3404420cd1a573ab8fe860f0e958e0af5f49c4c9))


### Bug Fixes

* **assets:** bound the coded float channels of a clip by its own bits and a per-animation budget ([11b8452](https://github.com/TGIANN/cfx-lua-ls/commit/11b8452780d26cccaf897ee138ead25823873fae))
* **lint:** re-check open files when a translation table changes ([a7cb45d](https://github.com/TGIANN/cfx-lua-ls/commit/a7cb45d48966c0f81ed8d9580022ee2c6b50586b))

## [1.6.1](https://github.com/TGIANN/cfx-lua-ls/compare/v1.6.0...v1.6.1) (2026-12-02)


### Bug Fixes

* **release:** bump cfx-lua-assets in Cargo.lock so the release builds with --locked ([6fe1cee](https://github.com/TGIANN/cfx-lua-ls/commit/6fe1cee6e4e3bc0886445cf374718267c8654a4f))

## [1.6.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.5.0...v1.6.0) (2026-12-02)


### New Features

* GTA V model and animation names on by default, with the asset viewer and stream folder audit ([4efed55](https://github.com/TGIANN/cfx-lua-ls/commit/4efed55283a59f6700d8c7ab1a99cd592aff911f))
* Lua 5.5 for GTA V Enhanced behind runtime.version ([1b4a9b8](https://github.com/TGIANN/cfx-lua-ls/commit/1b4a9b864c4946a47dcbcd29ee6b1d7b795f96fe))
* Lua 5.5 rules for FiveM for GTA V Enhanced: global as a name, assigned for variables, nil errors ([8118124](https://github.com/TGIANN/cfx-lua-ls/commit/81181247cda5e60d8c56e0409399db4a94b3a35d))


### Bug Fixes

* **assets:** bound ycd reading by the page size and reject looping entries ([9dab360](https://github.com/TGIANN/cfx-lua-ls/commit/9dab360fd0dd447cb1b0430a59c7ca452efffd2c))
* Lua 5.5 globals in the index, symbols and fixes ([988475e](https://github.com/TGIANN/cfx-lua-ls/commit/988475e8e3aa42f662b2eaff43f40ae8a1abd08b))

## [1.5.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.4.0...v1.5.0) (2026-11-28)


### New Features

* **ai-lib:** ai/cache-* suggests aiLib.cache for PlayerPedId, PlayerId, GetPlayerServerId, the own vehicle and weapon ([f64c02c](https://github.com/TGIANN/cfx-lua-ls/commit/f64c02c287ac0e4732d12fe8744a8ec8e1be2160))
* **ai-lib:** aiLib. completes the modules of the file's side; ai/wrong-side flags a module of the other side ([3d353b9](https://github.com/TGIANN/cfx-lua-ls/commit/3d353b9837ba1bbd0a0a4c33135407e4c3f243fa))
* **ai-lib:** events and callbacks of aiLib in the event index ([872dac4](https://github.com/TGIANN/cfx-lua-ls/commit/872dac40089e886466f3f27b6fe27c1ad9aed60e))
* **ai-lib:** unchecked-net-arg reads aiLib.onClientEvent and aiLib.onClientCallback handlers ([058f755](https://github.com/TGIANN/cfx-lua-ls/commit/058f755fe037eb7b8c07603355f5bad4b6234115))
* **ts:** edited TypeScript files update the index without a restart ([4c019d9](https://github.com/TGIANN/cfx-lua-ls/commit/4c019d91c21e15eed6269578f239d4be3d287cf0))
* **ts:** read exports and events from TypeScript sources ([0a53f11](https://github.com/TGIANN/cfx-lua-ls/commit/0a53f1152f5e763eac6b1d540b45d3fafbbd2dcd))


### Bug Fixes

* **lint:** own deprecations are a struck-through hint, not hidden ([f9b162b](https://github.com/TGIANN/cfx-lua-ls/commit/f9b162b2b19faff9ab91d294b96275cbfe398e3b))
* **lint:** placeholders, own deprecations and directive notes ([588607a](https://github.com/TGIANN/cfx-lua-ls/commit/588607aef4deaab7fb09a5d5ff1013167475e18c))
* **types:** a global, local or table with `---@class` on its assignment has the class's fields in other files ([0f9a2d8](https://github.com/TGIANN/cfx-lua-ls/commit/0f9a2d8f77021da4d55e4c5dfb7e86053f9197b5))
* **workspace:** `check .` inside a resource names it after its folder ([9f9b11c](https://github.com/TGIANN/cfx-lua-ls/commit/9f9b11c74b630c0c4a6214beef1e9049b4302695))


### Performance

* **exports:** a resource reading its own exports while registering them builds the list once ([9f9b11c](https://github.com/TGIANN/cfx-lua-ls/commit/9f9b11c74b630c0c4a6214beef1e9049b4302695))

## [1.4.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.3.0...v1.4.0) (2026-11-26)


### New Features

* **lint:** calls to documented functions of other files are checked, overloads included ([c425451](https://github.com/TGIANN/cfx-lua-ls/commit/c42545100929f5294134810c67f0c312d33b310c))
* **lint:** check calls through exports, lone locals and agreeing definitions ([2a6ce4c](https://github.com/TGIANN/cfx-lua-ls/commit/2a6ce4c67ce1aa8f15a3efa5e5724b882c90c9e1))
* **lint:** fivem/event-argument-count and fivem/event-missing-arguments check triggers against their handlers ([8f682bd](https://github.com/TGIANN/cfx-lua-ls/commit/8f682bddeabf4b52a2214bf256dce742f422d2e2))
* **lint:** missing-fields and type mismatches check against classes of the resource's other files ([529a6ff](https://github.com/TGIANN/cfx-lua-ls/commit/529a6ffc459bc44ec0e1ac3d9540e34359fbbde8))
* **lint:** ox/missing-locale reports locale keys no locale file has ([d057ec6](https://github.com/TGIANN/cfx-lua-ls/commit/d057ec619da7a6ae6ea034c2e4eab9a7c29a1465))
* **lint:** security/sql-concatenation reports values joined into MySQL queries ([7269ef9](https://github.com/TGIANN/cfx-lua-ls/commit/7269ef961c9b2b5736747be410f130d0dcad027b))


### Bug Fixes

* **lint:** cast-local-type checks an a and b value assigned to a local ([59815c8](https://github.com/TGIANN/cfx-lua-ls/commit/59815c85aba8aba7fe1e472661719289ab15aaa2))
* **lint:** cross-file call checks skip a local shadowing the global and a signature whose types mean other classes here ([6a0d7ac](https://github.com/TGIANN/cfx-lua-ls/commit/6a0d7acc3cfd49977560e4e778ddd1990b0ffa33))
* **lint:** perf/concat-in-loop skips a local declared in the loop ([923723a](https://github.com/TGIANN/cfx-lua-ls/commit/923723a0e185fe85b666f8b4c3fa474eb04eeacf))
* **lint:** unsigned-hash skips the hash fields game events send unsigned ([288ddb1](https://github.com/TGIANN/cfx-lua-ls/commit/288ddb1c7867389a2303cb15356d8be3df6e17b4))
* **lsp:** hover and completion follow a table an export returns through an alias ([3ec7434](https://github.com/TGIANN/cfx-lua-ls/commit/3ec7434b54f5b8ed62775f8860d44b5af7758250))
* **types:** a doc comment above a blank line is not the next statement's, as in LuaLS ([7012f31](https://github.com/TGIANN/cfx-lua-ls/commit/7012f31ed90d9e5911b62b675b0d749ae9665484))
* **types:** a type() test of a field narrows the field ([a6f7b8d](https://github.com/TGIANN/cfx-lua-ls/commit/a6f7b8dd869031be1dd413dc33f10f6aa4b5b966))
* **types:** a type() test whose branch rewrites the local narrows it after the if ([515d7dd](https://github.com/TGIANN/cfx-lua-ls/commit/515d7ddc1aed7fc9f6a58405b8a6358f66b068b8))
* **types:** type(x) tests narrow when false, after an early return and in else branches ([f88de69](https://github.com/TGIANN/cfx-lua-ls/commit/f88de6972282ddeb07c95e1c5f49bcf145de8a09))
* **types:** x == 'a' or x == 'b' narrows a union of literals to the values tested ([9a2fd65](https://github.com/TGIANN/cfx-lua-ls/commit/9a2fd650b02a8b1967f626df147ecfab949990ef))


### Performance

* **types:** field type narrowing reads only the conditions above the field ([5e4e3d3](https://github.com/TGIANN/cfx-lua-ls/commit/5e4e3d3870ce7f3e14e9becfffc2a01186ca2e75))

## [1.3.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.2.0...v1.3.0) (2026-11-26)


### New Features

* **lsp:** Lua.workspace.library folders give definitions to a single opened resource ([a842781](https://github.com/TGIANN/cfx-lua-ls/commit/a84278126ed326711da6c8100163ce08572a9bfa))


### Bug Fixes

* **lsp:** _G.X and _ENV.X define the global X, so ox_lib's lib.onCache and server lib.notify resolve ([55413df](https://github.com/TGIANN/cfx-lua-ls/commit/55413df45a36d0bc153db7dd7ef128e4ed7f9cbd))

## [1.2.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.1.0...v1.2.0) (2026-11-26)


### New Features

* **vscode:** extension icon, gallery banner and repository links ([2e64e91](https://github.com/TGIANN/cfx-lua-ls/commit/2e64e91e4342689cc036201b7015015fb9dd2359))

## [1.1.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.0.0...v1.1.0) (2026-11-26)


### New Features

* callback params from overloads, function keyword shows the expected fun, class overload calls, type() keeps fun shapes ([8b3266f](https://github.com/TGIANN/cfx-lua-ls/commit/8b3266f2b54c69d382e531408b477006d2e2c70c))
* closures read upvalues from where they are defined; a local with no value is unknown until written; writes in nested functions do not flow ([7515538](https://github.com/TGIANN/cfx-lua-ls/commit/75155382eb8998dec378d525334ce95d5e69d6ac))
* diagnostics for enum fields, generic bounds, class overload calls, dot-defined methods, union missing-fields ([8a4c342](https://github.com/TGIANN/cfx-lua-ls/commit/8a4c342fbf8608aa1df3f1edd089d07473499b40))
* fields written on a class variable are seen through its values; strings read stringlib ([1af746f](https://github.com/TGIANN/cfx-lua-ls/commit/1af746fc15f48a620fef5264476f3a808b21a624))
* generic arguments of parent classes, methods found through the object's class, class generics in method returns ([7517971](https://github.com/TGIANN/cfx-lua-ls/commit/7517971e89b1c260c01a767de77ddb254d7f1689))
* generic class operators, params from parent fun fields, LuaLS overload scoring ([56ecf8e](https://github.com/TGIANN/cfx-lua-ls/commit/56ecf8e80baa3f464e696febe9b0aa14afe607f7))
* generics bound late on returned funs; self of : functions; inherited member functions ([2d2c763](https://github.com/TGIANN/cfx-lua-ls/commit/2d2c763b7d16ee2b824857bbe1c965baedf26ace))
* **ide:** Lua.runtime.special for every builtin the type engine knows, Lua.hover.expandAlias, inference 524 -&gt; 608 of 608 (see docs/ROADMAP.md phase 5) ([8d3ee8b](https://github.com/TGIANN/cfx-lua-ls/commit/8d3ee8b2ae31e446393ff41e1033e72549443a44))
* **ide:** package visibility across files (---[@field](https://github.com/field) package, ---[@package](https://github.com/package), Lua.doc.packageName) reports invisible ([d7d8bab](https://github.com/TGIANN/cfx-lua-ls/commit/d7d8bab6585018763cd69bafd8c006c53b09afa0))
* inferred types print as LuaLS prints them; type cases run with their LuaLS settings ([ecf1cc8](https://github.com/TGIANN/cfx-lua-ls/commit/ecf1cc882bfa27d5cd7eadf8b903bc5aadc1a4fe))
* inline fun&lt;T&gt; generics, callback returns and params bind generics, generic aliases, library generics (next) ([9274ab8](https://github.com/TGIANN/cfx-lua-ls/commit/9274ab83b63a952734218cba4bfc187e8d25c5a4))
* **lint:** add name-style-check, spell-check, codestyle-check and unnecessary-assert ([cd6f1d3](https://github.com/TGIANN/cfx-lua-ls/commit/cd6f1d316e623b958930222eedc08ee76f3ff638))
* **lint:** LuaLS diagnostic groups, first finding per place, narrower unnecessary-assert ([c3c7a25](https://github.com/TGIANN/cfx-lua-ls/commit/c3c7a258ddac7e153b8d2fdbad724df87c094c71))
* LuaLS type switches, cfx.lualsCompat, every LuaLS diagnostic case scored with its settings ([bb027ec](https://github.com/TGIANN/cfx-lua-ls/commit/bb027ecc1908dd3dbdb2e7ab59ff7fec1d2a3898))
* type checks compare table shapes, class-tagged local values and fields typed by the class's own writes ([384181c](https://github.com/TGIANN/cfx-lua-ls/commit/384181c29f7253ad20a8752ab0de4a2fd848c0cd))
* variadic return tails, generic shapes, closure params from bound generics, bare generic classes, integer-keyed constructor reads ([9fd9456](https://github.com/TGIANN/cfx-lua-ls/commit/9fd9456ea9f345217e7b2eb83cd5d869c7b4ce26))


### Bug Fixes

* **ide:** hover paths are read in a loop, so a.b.b... chains thousands of links long no longer overflow the stack ([5b3face](https://github.com/TGIANN/cfx-lua-ls/commit/5b3face02bc431446564f54359d5029415414bf7))
* **lint:** unnecessary-assert checks version and side; VS Code declares Lua.spell.dict and Lua.nameStyle.config ([a9aebaf](https://github.com/TGIANN/cfx-lua-ls/commit/a9aebaf5acae330bda57b9451133cc683e0e7cc9))
* LuaLS's nil rules under strict nil checks; harness guards compat cases and runs compat alone ([901ad2a](https://github.com/TGIANN/cfx-lua-ls/commit/901ad2a5b76dca0d325867bebcb22df9fffc1d16))


### Performance

* index class field writes and class-tagged globals once per file; library calls parse docs only for generics ([15b1be9](https://github.com/TGIANN/cfx-lua-ls/commit/15b1be9247e331a46efc9ea693a4e516e39beca5))


### Documentation

* **roadmap:** record the corpus A baseline measurement ([8965621](https://github.com/TGIANN/cfx-lua-ls/commit/8965621ac98f5282ea7bcbf593bfc643f55484f8))

## 1.0.0 (2026-11-18)


### New Features

* assign-type-mismatch checks table constructor entries against the declared type ([6341350](https://github.com/TGIANN/cfx-lua-ls/commit/6341350ea3a9464f24229e3bd3ff695cc546d02b))
* cast-local-type and assign-type-mismatch read ---[@type](https://github.com/type) on assignments, literal types, fractional numbers and table&lt;K, V&gt; ([85ecfaf](https://github.com/TGIANN/cfx-lua-ls/commit/85ecfaf081a857dbb38a3dac456d98016b6d21bc))
* cfx-lua-ls, a Lua language server for FiveM (CfxLua), ported from LuaLS ([8e94d8e](https://github.com/TGIANN/cfx-lua-ls/commit/8e94d8ebd8bea3bed0d087cfc92859a53f7a5f2b))
* inference narrows the falsy side, a truthy boolean to true, and type() tests inside and ([6fb7eb0](https://github.com/TGIANN/cfx-lua-ls/commit/6fb7eb098ced89f67c491e09bdc290761e46b014))
* inference reads detached ---[@cast](https://github.com/cast), same-line ---[@type](https://github.com/type) and types and/or as LuaLS does ([21d7eda](https://github.com/TGIANN/cfx-lua-ls/commit/21d7edac67bd7938d548d0f3e4e123ef68cbb3fe))
* type checks read enums and aliases, typed local values, and multi-value calls returned last ([9787701](https://github.com/TGIANN/cfx-lua-ls/commit/978770179491d04ab1141b4e63a7b2a7949b330a))
* typed references follow a call's later values and generic returns ([027aba4](https://github.com/TGIANN/cfx-lua-ls/commit/027aba4eaeea87a109909c0af04847e84f478c0e))


### Bug Fixes

* typed field rename refuses a global table handed on in the resources searched ([6a059ba](https://github.com/TGIANN/cfx-lua-ls/commit/6a059ba3ae27e478f61c14ee7f71b3be5e4dfd4f))


### Performance

* cache each local's declaring statement and the typed field writes, linear on long blocks ([06c563d](https://github.com/TGIANN/cfx-lua-ls/commit/06c563dcaf0000d4d879f6acd8add541b00f13ee))


### Miscellaneous Chores

* release 1.0.0 ([ef91832](https://github.com/TGIANN/cfx-lua-ls/commit/ef91832519cddc43dd3170e190b8f8c17ce8264b))
