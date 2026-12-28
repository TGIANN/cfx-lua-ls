# Changelog

## [2.1.0](https://github.com/TGIANN/cfx-lua-ls/compare/v2.0.3...v2.1.0) (2026-12-28)


### New Features

* run console commands on the local server over RCON (MCP, CLI, VS Code) ([2ebf88f](https://github.com/TGIANN/cfx-lua-ls/commit/2ebf88f0bb0d794845624365faf040ad5fc512f1))
* script errors of the running server and client on their lines (Problems, MCP runtime_errors) ([e54f851](https://github.com/TGIANN/cfx-lua-ls/commit/e54f851307dd24ebf1ebf927fd9fb7ae8c792181))


### Bug Fixes

* a server command whose answer is lost runs once; runtime errors only of this server's client ([f45732f](https://github.com/TGIANN/cfx-lua-ls/commit/f45732fd822924515c7c82f64eb25627064b387f))
* commands from two clients at once, new runtime errors past the limit, exports named in JavaScript comments ([d8ecb42](https://github.com/TGIANN/cfx-lua-ls/commit/d8ecb42840f3698b6eb94452311c7b7f36115934))
* **lint:** a comment that ends in exports does not hide a resource's unknown exports ([1690e25](https://github.com/TGIANN/cfx-lua-ls/commit/1690e254c77e893549b88c10823100e99311b5f9))
* **lint:** exports held as globalThis.exports in a minified bundle are not unknown ([205f41d](https://github.com/TGIANN/cfx-lua-ls/commit/205f41dfa96abcbb9e54f2cea99e71d3d135f897))

## [2.0.3](https://github.com/TGIANN/cfx-lua-ls/compare/v2.0.2...v2.0.3) (2026-12-25)


### Documentation

* short, visual READMEs; the details move to docs/FEATURES.md, CLI.md and MCP.md ([e10e028](https://github.com/TGIANN/cfx-lua-ls/commit/e10e0281009c21a02ceea1a0a1eb8fad7ba13c14))

## [2.0.2](https://github.com/TGIANN/cfx-lua-ls/compare/v2.0.1...v2.0.2) (2026-12-25)


### Bug Fixes

* **vscode:** .lua files stay Lua when the Luau extension is installed ([d85c6af](https://github.com/TGIANN/cfx-lua-ls/commit/d85c6af6806ed225ff77a5cc12c77ac2ce536046))

## [2.0.1](https://github.com/TGIANN/cfx-lua-ls/compare/v2.0.0...v2.0.1) (2026-12-22)


### Bug Fixes

* **lint:** ox/request-asset leaves a scaleform movie requested with another native alone ([befba49](https://github.com/TGIANN/cfx-lua-ls/commit/befba491d66d1ce823136497cb49cb4f5321fd03))

## [2.0.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.20.0...v2.0.0) (2026-12-21)


### ⚠ BREAKING CHANGES

* remove .tlua; plain Lua with "cfx.strict": "full" replaces it

### New Features

* **build:** a project's built manifest lists globbed scripts as files, modules before their importers ([d2e1302](https://github.com/TGIANN/cfx-lua-ls/commit/d2e1302746ec857abb4ff7a8e431b32b0b312941))
* cfx.strict full, ---@event/@state/[@export](https://github.com/export) tags, --[@as](https://github.com/as) line casts, tlua eject command ([e08412f](https://github.com/TGIANN/cfx-lua-ls/commit/e08412f8f05bd9042ba8c6055a4a9b961fe0bc9a))
* Claude Code plugin (language server, MCP, fivem-lua skill) and an agents command that writes the same guide into AGENTS.md ([c3c1502](https://github.com/TGIANN/cfx-lua-ls/commit/c3c15020ecbc434ccf14e2e4f5dbb5f79e686243))
* **cli:** --format agent and MCP check format agent, short diagnostics with source line and fix for AI agents ([a3e167e](https://github.com/TGIANN/cfx-lua-ls/commit/a3e167e177abeea18e2db4dd738c468e7a49e8ce))
* format command, and a Claude Code hook that formats the Lua lines an edit wrote ([c887abc](https://github.com/TGIANN/cfx-lua-ls/commit/c887abc987f0f5a3c750d6856383b6066b676702))
* **lint:** undefined-global names the closest global with a quick fix that --fix never applies ([642ff41](https://github.com/TGIANN/cfx-lua-ls/commit/642ff41d7caa9fa9ef827a5c7d8573fe1269abb5))
* **lsp:** build a saved .tlua and the files whose build reads it ([355437c](https://github.com/TGIANN/cfx-lua-ls/commit/355437cbe48cd2d68aeb23f17a9befb66f7ad11b))
* **mcp:** context tool, what a file can use (side, other files' globals with members and signatures, exports, events) in one call ([8da56c6](https://github.com/TGIANN/cfx-lua-ls/commit/8da56c6be46d4c708785328acbe4ee1a3d5b68ca))
* remove .tlua; plain Lua with "cfx.strict": "full" replaces it ([7c5a3e9](https://github.com/TGIANN/cfx-lua-ls/commit/7c5a3e94da46ef8f23341f4d2436856a751331e3))
* **semantic:** colour the type text of a doc line piece by piece, not through the editor grammar ([76f02fa](https://github.com/TGIANN/cfx-lua-ls/commit/76f02fa798c9b2ae21a2c9ccea48ce0039ba2ef9))
* **syntax:** read !=, &&, || and ! as Lua's operators with one error that names them ([7ca710f](https://github.com/TGIANN/cfx-lua-ls/commit/7ca710f66517c4fa1901ba3746557a9cc228bc01))
* **tlua:** a .tlua file sets no globals (module-global); declare global names one other code reads ([40eae57](https://github.com/TGIANN/cfx-lua-ls/commit/40eae57d139cdf0bd108336467e2ee46a980d30e))
* **tlua:** a project keeps its sources in src and builds into the resource; migrate --project moves one ([6e15051](https://github.com/TGIANN/cfx-lua-ls/commit/6e15051eed4667bcc407d9f85a9a66b7bfb9d292))
* **tlua:** a table local's type is fixed where it is made (table-shape); its fix and migrate --tlua write the type ([8779346](https://github.com/TGIANN/cfx-lua-ls/commit/8779346b30169558179926ca0104c840830f69dd))
* **types:** a .tlua local made from {} and only given elements is an evolving array; table-shape reads a field under a comment and takes function values ([41b5a18](https://github.com/TGIANN/cfx-lua-ls/commit/41b5a188e1925aeffd5d48806da735ebd981016d))
* **vscode:** restart the server when the program at server.path is replaced; tools/dev-server.sh installs a local build there ([0b21413](https://github.com/TGIANN/cfx-lua-ls/commit/0b21413dd5292d3caade1d7b4c22d6b706a8fedb))


### Bug Fixes

* a page alias import resolves its ESM .js name to the .ts source instead of a disk lookup; T? and a?: T compare as T|nil, a ...: T return stays distinct ([61c6b80](https://github.com/TGIANN/cfx-lua-ls/commit/61c6b8035fb224a9a65840f20263295d363abcf8))
* declaration-conflict back for ---@event/@state/[@export](https://github.com/export) tags; event-argument-field skips triggers bound for the other side; a tsconfig alias is a page import only when it names a page file ([88e5ed5](https://github.com/TGIANN/cfx-lua-ls/commit/88e5ed526d5184054f4998aad210ec06600bf32d))
* declarations conflict only on a different type (parameter names, union order and T? do not count); public queries never parse an escrow file; an alias target found on disk keeps an import local ([e5e62e4](https://github.com/TGIANN/cfx-lua-ls/commit/e5e62e46946b1ee78030640b5a899f67dabe348a))
* **eject:** indent a callback moved to its own line, one line ending per file ([063004d](https://github.com/TGIANN/cfx-lua-ls/commit/063004d1cde4a1dcc5cf732679c308db60f5fde7))
* **lsp:** a .lua built from the .tlua next to it reports no diagnostics ([0199d3c](https://github.com/TGIANN/cfx-lua-ls/commit/0199d3c6344310a613189239cc720d50cd6b241a))
* **lsp:** do not read a home folder or disk root workspace whole, read the opened file's server ([58bb53f](https://github.com/TGIANN/cfx-lua-ls/commit/58bb53fa0850904d4f01daefd400b99c6a1c45fb))
* **mcp:** context refuses an escrow file instead of parsing it ([22a050f](https://github.com/TGIANN/cfx-lua-ls/commit/22a050f8f52f5f9cade83931e85a973051d0560f))
* **nui:** a named tsconfig alias always marks a page import; a catch-all one only when it names a page file ([e0510f2](https://github.com/TGIANN/cfx-lua-ls/commit/e0510f27e13deb62751ba885f4ebfee96593c3a8))
* **nui:** an alias makes an import the page's unless it names a NUI library that resolves to no page file ([690175f](https://github.com/TGIANN/cfx-lua-ls/commit/690175f86e3ab2afd3bff8591ec80add8e4a59d1))
* **nui:** through a catch-all alias an import is the page's only when it names a page file ([e3083e7](https://github.com/TGIANN/cfx-lua-ls/commit/e3083e7ab3ce1377b9ff7bc09637e46dee8c322b))
* **types:** follow tsconfig path aliases in NUI pages; a call may set a field of a table other code holds ([f57fac8](https://github.com/TGIANN/cfx-lua-ls/commit/f57fac84ec12f3266b182bf88f73d575da24e421))
* **vscode:** make cfx-lua-ls the default formatter for lua and tlua ([a3f46be](https://github.com/TGIANN/cfx-lua-ls/commit/a3f46be52a81cfa0de163b0d37da815c92639872))
* **workspace:** a project's interface members written by an importer under src count, matched by module key ([766dd4b](https://github.com/TGIANN/cfx-lua-ls/commit/766dd4b494252df5f60b0b564a57455bb8972b8a))


### Performance

* **build:** a module read through its table is kept in a local of the importer; imports end with ; only before a line starting with ( ([da8dad2](https://github.com/TGIANN/cfx-lua-ls/commit/da8dad2f873e33d9113ca232c51222a99e3208eb))
* **build:** check and build files in parallel against one index; watch writes the saved file first ([15b9e8a](https://github.com/TGIANN/cfx-lua-ls/commit/15b9e8a46552f26fe31631a5cff6018ea15db066))
* embed the library and spelling dictionaries once, not once per use (exe 42.8 to 22.8 MB, start 270 to 190 ms) ([3b13b8f](https://github.com/TGIANN/cfx-lua-ls/commit/3b13b8fe654341aaabc7db621d666abada4aeef2))
* **ide:** find a class's declarations in a resource through the class index, not every file ([b919fbe](https://github.com/TGIANN/cfx-lua-ls/commit/b919fbe6c38a3eaf33ac46489319b4765cdb841d))
* **ide:** keep importers typed while a module types the same, through syntax errors and shifted locals; FxHash maps; cache plugin entry texts ([b5bb46e](https://github.com/TGIANN/cfx-lua-ls/commit/b5bb46e24e81666f3600971ade84380214a9a31f))
* **ide:** match a manifest entry without wildcards by comparing it, without the glob matcher ([c88a4b3](https://github.com/TGIANN/cfx-lua-ls/commit/c88a4b33e1ece10c658078bbbc8848aacf26a3c3))
* **ide:** remember a module's importers per query and look a global's owners up by position ([c003a84](https://github.com/TGIANN/cfx-lua-ls/commit/c003a846bd3124d518d8113e3f41f950ecea1310))
* **ide:** walk the workspace folders in parallel ([424c2f8](https://github.com/TGIANN/cfx-lua-ls/commit/424c2f81b1cf0d081cc5940110f46ba002c61fe7))
* **lsp:** check an edit 150 ms after typing pauses ([88c1014](https://github.com/TGIANN/cfx-lua-ls/commit/88c1014f4008b9024786f304dbccef8421ce4c54))
* **lsp:** publish an edit's diagnostics when typing pauses, not on every keystroke ([b6b01b3](https://github.com/TGIANN/cfx-lua-ls/commit/b6b01b3f3c0cf2c3fa9bbf03649ab44a99c3ecaf))
* **lsp:** read library folders the editor's settings add into the scanned workspace instead of scanning it again ([a0a6af5](https://github.com/TGIANN/cfx-lua-ls/commit/a0a6af5f2b9483606dcdf0402654da64cd598180))
* **lsp:** send an edit's syntax errors at once, before its check ([1f02cd3](https://github.com/TGIANN/cfx-lua-ls/commit/1f02cd3e26f644d124c313351afe1c6cd75648f6))
* **lsp:** stop a check when the editor sends something, reuse its lints for code actions, cache load positions and module files ([d0c9abe](https://github.com/TGIANN/cfx-lua-ls/commit/d0c9abe39fb67f287625c83f18a9d37b3a8d864c))
* **lsp:** use mimalloc as the server's allocator ([1ed96cc](https://github.com/TGIANN/cfx-lua-ls/commit/1ed96cca127ae56b87e9df0da4c1a94237af47cf))
* **types:** work out once per file which local tables other code may reach ([a2229c5](https://github.com/TGIANN/cfx-lua-ls/commit/a2229c552d1c23e1c07c97d24cf9e8c6b8e47b8e))


### Code Refactoring

* split types, query, workspace and api into topic modules; drop dead is/asserts predicates; code map in CLAUDE.md ([7695352](https://github.com/TGIANN/cfx-lua-ls/commit/769535215301efad9e21f15c8b85be4d6e6d5736))

## [1.20.0](https://github.com/TGIANN/cfx-lua-ls/compare/v1.19.1...v1.20.0) (2026-12-18)


### New Features

* **migrate:** --tlua finishes .tlua files only; a call's one function argument takes the block above it, a fun with several returns goes in parentheses ([3218877](https://github.com/TGIANN/cfx-lua-ls/commit/321887706575f5d8498ffcb407e1d835f0c0adec))
* **migrate:** a ---[@type](https://github.com/type) after a table field or local on its line goes inline ([1892103](https://github.com/TGIANN/cfx-lua-ls/commit/1892103a8369028d4f83a09fa7378525c1c64f8a))
* **migrate:** a .tlua file's remaining tags go inline, their descriptions to the doc text, a free-standing class to an interface ([82ff94b](https://github.com/TGIANN/cfx-lua-ls/commit/82ff94b1a057883be3f4e5c7be4bb7fb40b3bb34))
* **migrate:** a described alias in a .tlua file becomes a type with its text on a line above ([0d5e881](https://github.com/TGIANN/cfx-lua-ls/commit/0d5e881e3ec657b553555525c55f00285996cd6c))
* **migrate:** a typed assignment in a .tlua file takes a cast; a table constructor keeps its tag unless the type is a map or a list ([1c9c20b](https://github.com/TGIANN/cfx-lua-ls/commit/1c9c20bb603ddc4e431c02387b5d0bc403718f27))
* **migrate:** a typed table constructor field in a .tlua file takes a cast ([72a9aab](https://github.com/TGIANN/cfx-lua-ls/commit/72a9aab9c96cad06de1bf3531a1dd7b7e83065c5))
* **migrate:** an inline --[[[@as](https://github.com/as) T]] cast in a .tlua file becomes 'as T' ([9272264](https://github.com/TGIANN/cfx-lua-ls/commit/9272264d32925108d9c741f81ff90b285c25c3bf))
* **migrate:** migrate --tlua writes a ---[@class](https://github.com/class) table as an interface the table is cast to, with what every file of the resource writes on it ([f556dcc](https://github.com/TGIANN/cfx-lua-ls/commit/f556dcc984c6f4b5ba3a2d3cf18b48ce02d111d4))
* **nui:** a sent table weighs values whose inferred type holds (comparisons, arithmetic, locals only their function writes) ([1a286c7](https://github.com/TGIANN/cfx-lua-ls/commit/1a286c7786a955abbf2a430bc3b14c795aa07f9d))
* **nui:** fivem/nui-payload-unchecked lists the payload fields the type check cannot weigh ([d7aedae](https://github.com/TGIANN/cfx-lua-ls/commit/d7aedaeeeee466461d688497854acc65a1fe52a1))
* **nui:** the payload hint is on by default ([bdb33dc](https://github.com/TGIANN/cfx-lua-ls/commit/bdb33dcc8e3f1708ca0a87c75dd359ea62f9c21d))
* **tlua:** a cast whose value and type fit neither way is cast-type-mismatch, entry by entry in a constructor ([e6d3adc](https://github.com/TGIANN/cfx-lua-ls/commit/e6d3adc432a1e6f6ff40d7e8fe701d640cb9218c))
* **tlua:** a module that loads later may be imported when read only inside functions, read through its table at each use ([9c9aecc](https://github.com/TGIANN/cfx-lua-ls/commit/9c9aecc9a33fddc984f24ba2ddd2651d9312c1d8))
* **tlua:** the strict profile asks every function that returns a value for its return type, and _ and ... for theirs ([2edd2da](https://github.com/TGIANN/cfx-lua-ls/commit/2edd2dad956226f3363241ed6fbd43b716dfb24c))
* **types:** a .tlua class table implements its interface, a required method no file of the resource writes is missing-fields ([163d5c4](https://github.com/TGIANN/cfx-lua-ls/commit/163d5c4302754ef4943d5e63505a44240d5745fd))
* **vscode:** nest each built .lua under its .tlua in the explorer ([4e69149](https://github.com/TGIANN/cfx-lua-ls/commit/4e6914939e20751221492c41aa8b30b70dd54c05))


### Bug Fixes

* **api:** a class turning into an interface changes the file's shape ([a14ea41](https://github.com/TGIANN/cfx-lua-ls/commit/a14ea412056d115cd40e64b3e7d1b9f597f07bc9))
* **api:** a method another file adds to an imported class table belongs to the class ([73cbc57](https://github.com/TGIANN/cfx-lua-ls/commit/73cbc57456588017e573a573cc4f230b1fe719c8))
* **api:** another file's function that only raises gives no nil ([db604b6](https://github.com/TGIANN/cfx-lua-ls/commit/db604b6e862e1afaa745d2a2adc277f25f43023b))
* **api:** another file's function whose body returns no value gives nil ([771f986](https://github.com/TGIANN/cfx-lua-ls/commit/771f986673739b60895e1419fdc2f1d94894a598))
* **check:** a .tlua of a resource is checked even when no manifest line loads its build ([32fe8f7](https://github.com/TGIANN/cfx-lua-ls/commit/32fe8f77e4ebdbc2afef81b6bb90df349c176c2a))
* **library:** string.strsplit returns strings ([2e85a1d](https://github.com/TGIANN/cfx-lua-ls/commit/2e85a1d3793ff59a21a5804e454352d0c0a638cb))
* **library:** the generator applies our edits to the reference sources and gives the checked-in library again ([5e15151](https://github.com/TGIANN/cfx-lua-ls/commit/5e1515142940308ae9aa58f45a64637b636ea31f))
* **library:** the strsplit return type is one of the library generator's edits ([9568901](https://github.com/TGIANN/cfx-lua-ls/commit/9568901065421e6ae499ef804499a5f8f00f4742))
* **lint:** a class table on a path reads its parent's protected members, as LuaLS (ox_lib lib.ped.__name) ([27f6e04](https://github.com/TGIANN/cfx-lua-ls/commit/27f6e048c556e2ed26c35d5a23e8415e543d7500))
* **lint:** a function statement on a parameter typed only by its callback shape is silent in .lua, as an assignment is ([c280165](https://github.com/TGIANN/cfx-lua-ls/commit/c280165aa9faf9c51293b0a320a90870b4bca098))
* **lint:** a function statement on a typed local or a class field of another type is reported, as LuaLS ([171f619](https://github.com/TGIANN/cfx-lua-ls/commit/171f619b7fb567a04da30f4fe589544b760fa1a7))
* **lint:** a member's declared fun type counts beside its body for the argument count ([b923cbd](https://github.com/TGIANN/cfx-lua-ls/commit/b923cbdf827410aed021afb5317d7cda49cfd8ac))
* **lint:** a method defined on an imported ---[@class](https://github.com/class) table is no field injection ([d447556](https://github.com/TGIANN/cfx-lua-ls/commit/d447556130d730c6336d7ee37bb1c8de7b8d90ca))
* **lint:** a vector given to a native under the typed bridge is not spread ([29cd600](https://github.com/TGIANN/cfx-lua-ls/commit/29cd6007c22bba4cd6e825d24b2a7bbbf9a7ec04))
* **lint:** an optional member's declared fun type counts for the argument count too ([d6b464f](https://github.com/TGIANN/cfx-lua-ls/commit/d6b464f4bb012694e6673c4579162f34c782e6b2))
* **lint:** fivem/unloaded-global leaves a global a ---[@meta](https://github.com/meta) file declares ([e63c8b0](https://github.com/TGIANN/cfx-lua-ls/commit/e63c8b0271e8177c4ea174f7913e194c0913c67e))
* **lint:** incomplete-signature-doc leaves a .tlua file under the strict profile to implicit-any and missing-return-type ([8156f36](https://github.com/TGIANN/cfx-lua-ls/commit/8156f36ec73b472af2860f63e7e92479e2a6df1a))
* **lint:** inject-field checks a union of classes, as LuaLS ([bfbc049](https://github.com/TGIANN/cfx-lua-ls/commit/bfbc049f40067005e734f5af1b8eedd42f785ec8))
* **lint:** invisible knows ox_lib and imported class tables, and a class table's own field hides a parent's private one ([729e823](https://github.com/TGIANN/cfx-lua-ls/commit/729e8235bffb5f3d7c5bad8942d2753c14fec58c))
* **lint:** invisible reads classes of other files, a method on another file's class table is the class's code ([5e0592e](https://github.com/TGIANN/cfx-lua-ls/commit/5e0592e23882df7e9a6fc5df0892d96ca9125d02))
* **lint:** missing-parameter and redundant-parameter count a call to an imported function, 'import { f }' and 'import * as m' alike ([5f5323c](https://github.com/TGIANN/cfx-lua-ls/commit/5f5323c56eb56b754dd145060103678e33b93e2a))
* **lint:** undefined-field sees the members a far export class writes on its own table ([7f15188](https://github.com/TGIANN/cfx-lua-ls/commit/7f15188183f94a4385a5c1dceb3b832305fa249a))
* **load-order:** the reads at load walk called local functions from a work list ([d250eef](https://github.com/TGIANN/cfx-lua-ls/commit/d250eef46bd04953e0109abc6277452144ecd696))
* **lsp:** hover, signature help, completion and inlay hints follow the native bridge ([f2da6de](https://github.com/TGIANN/cfx-lua-ls/commit/f2da6de0f7df58050b116492c4e87333e4c1cff8))
* **lsp:** the native bridge is read once per request; review follow-ups ([4a9f6c0](https://github.com/TGIANN/cfx-lua-ls/commit/4a9f6c0c380c6e4594cfa8524ca1f032999d58b7))
* **meta:** a .tlua global's type is its value's, in the file's context ([cb60940](https://github.com/TGIANN/cfx-lua-ls/commit/cb60940fb7854c317d292c9f9d6bd49a74f4da24))
* **meta:** a global first set to nil, or to a value holding a shape, gets no type ([542a9a6](https://github.com/TGIANN/cfx-lua-ls/commit/542a9a6d694e80bfea2f139e8377291e223dc723))
* **migrate:** a class member is typed by every write, and a class stays when a file cannot be read or a fun field is set on instances ([2da6a23](https://github.com/TGIANN/cfx-lua-ls/commit/2da6a233104a8b9bca4eae2d8a596a94866010f2))
* **migrate:** a fun returning T? stays a required member ([a8da9e8](https://github.com/TGIANN/cfx-lua-ls/commit/a8da9e84409b92ec5c037a96086aba8484d68cac))
* **migrate:** a fun with several returns inside another type is written in parentheses ([34664df](https://github.com/TGIANN/cfx-lua-ls/commit/34664dfffe79dc64c7d97ab4dbe5ce463eb2afd6))
* **migrate:** a map or list whose entries are tables keeps its type tag ([bed35fe](https://github.com/TGIANN/cfx-lua-ls/commit/bed35fefa6576b1e89a265db40bc11f9fc8276c2))
* **migrate:** a parameter's annotation types a value written from it, T? with nil is one optional member ([af053f5](https://github.com/TGIANN/cfx-lua-ls/commit/af053f51a82cbc9f2156a0c1160e5a71f7b1bc32))
* **migrate:** a self.x write in a method of a class table becomes an interface member too ([3836eea](https://github.com/TGIANN/cfx-lua-ls/commit/3836eea381f4d54f5765401243603dfeb953fd53))
* **migrate:** an escrowed or manifest .tlua file is skipped too ([1c64031](https://github.com/TGIANN/cfx-lua-ls/commit/1c64031ada0fe3687c0cf92b9c5a46ab60525d2b))
* **migrate:** an interface member keeps its type as the tag writes it ([f91b616](https://github.com/TGIANN/cfx-lua-ls/commit/f91b616d7c4456586a9538064f3e26b61f3129e5))
* **migrate:** whether a member is optional comes from its parsed type, not its text ([cabba6c](https://github.com/TGIANN/cfx-lua-ls/commit/cabba6ce0f6c990ab4f419015856ac1d743dd209))
* **natives:** a BOOL* out argument is an integer, as FiveM's Lua returns it ([a9a04da](https://github.com/TGIANN/cfx-lua-ls/commit/a9a04da095c1c42f4d45acc42c0911134f5eeb23))
* **natives:** a native's BOOL result is false or an integer, never true ([561144d](https://github.com/TGIANN/cfx-lua-ls/commit/561144d40a656def764d28a31793d7ed9de4b91d))
* **natives:** the RDR3 copy writes a native's BOOL result as false | integer ([f2e3c3a](https://github.com/TGIANN/cfx-lua-ls/commit/f2e3c3aa12f78a23879e44e250054d64d52a7cc9))
* **nui:** a field or variable named post does not hide the page's requests ([2d92fb8](https://github.com/TGIANN/cfx-lua-ls/commit/2d92fb8ccd74f5a254147473044a8214b8ff28f9))
* **nui:** a payload's tables inside tables are checked against the page's type ([b91903a](https://github.com/TGIANN/cfx-lua-ls/commit/b91903a37f900b618529ce38515f511c2299213e))
* **nui:** a request function the page defines itself is left out only where it is the one called ([6a4ea08](https://github.com/TGIANN/cfx-lua-ls/commit/6a4ea087a769cecfed91281dc3364d2c66cf2ba2))
* **nui:** a request name is the page's own only where it is taken from the file that defines it ([360aa72](https://github.com/TGIANN/cfx-lua-ls/commit/360aa72728399cb9b06de87f2cab79bf3658b54c))
* **nui:** a request name taken through a barrel is the page's own, one from a source the walk cannot read is counted ([93b7a8c](https://github.com/TGIANN/cfx-lua-ls/commit/93b7a8c04a7026a85b9eedb310cbd3f56a07cdef))
* **nui:** an inner table cast with [@as](https://github.com/as) is not checked against the page's type ([9eaf46e](https://github.com/TGIANN/cfx-lua-ls/commit/9eaf46e94b9f8976a739a794c673e864eec4dfa4))
* **nui:** payload checks read what other files type ([1d007b4](https://github.com/TGIANN/cfx-lua-ls/commit/1d007b4d21f001274d21e1c173393107f9c54027))
* **nui:** payload checks see global fields a ---[@type](https://github.com/type) declares in another file ([108edfc](https://github.com/TGIANN/cfx-lua-ls/commit/108edfced11cf513029d445a6c4278252a2feb63))
* **nui:** useNuiCallback, sendNui, fetchNuiRetry and useSendNui reach a callback ([a8e1d6e](https://github.com/TGIANN/cfx-lua-ls/commit/a8e1d6e2364b66cb7449dd6bc6602d6a1b9b304f))
* **ox_lib:** a module's file of the other side is not a definition on this side ([3b1d855](https://github.com/TGIANN/cfx-lua-ls/commit/3b1d85599f62e1fb0841cf55efef3b78e11d474a))
* **ox_lib:** lib.raycast's hit is an integer, as the shape test returns it ([b6737af](https://github.com/TGIANN/cfx-lua-ls/commit/b6737afbc88ede546eb149eb533e15744b72dd7f))
* **ox_lib:** the false of a cache handle is the literal false ([bf7349b](https://github.com/TGIANN/cfx-lua-ls/commit/bf7349b56c75a0c0f346bd90eff3cb705cf1e4b8))
* **oxmysql:** a query that starts with a value returns a table, a scalar of one any value ([bcc1611](https://github.com/TGIANN/cfx-lua-ls/commit/bcc16115d0a04fd744c6fa71c8ab3dcf26210f7f))
* **oxmysql:** a scalar of a column the schema does not give is any value ([a79e90a](https://github.com/TGIANN/cfx-lua-ls/commit/a79e90a32dbe72a320cdc82224d214f63037b1e0))
* **oxmysql:** SELECT 1 scalars are integer?, transactions boolean ([ed26505](https://github.com/TGIANN/cfx-lua-ls/commit/ed265052cc372432c9683776d44149900f767b94))
* **query:** a value read through a 'type X = typeof v' alias of another file reaches v ([6947de1](https://github.com/TGIANN/cfx-lua-ls/commit/6947de1fbfbb126e5cf7b173e6398ccd8457b9f2))
* **query:** fields an importer writes on a module table are seen only on its side ([ea7b424](https://github.com/TGIANN/cfx-lua-ls/commit/ea7b4242e950456aefd8a0cf7c7004d6e16b3875))
* **query:** fields an importer writes on a module's exported table are found there ([01f3fd2](https://github.com/TGIANN/cfx-lua-ls/commit/01f3fd27d0cf862672dbf1fd87fd0b91e23301df))
* sent_against keeps its doc; one allow on file_engine ([49bf862](https://github.com/TGIANN/cfx-lua-ls/commit/49bf862b2d0274e053acb93fb06c8315bb1da705))
* **tgiann-core:** the admin lib's modules are seen by scripts that load it ([1d64a61](https://github.com/TGIANN/cfx-lua-ls/commit/1d64a615dc754682980fadaabc1bbaa159d654fd))
* **tgiann-core:** the admin lib's side module globals are nil until AdminPanel.Define runs ([2cb3776](https://github.com/TGIANN/cfx-lua-ls/commit/2cb3776c928e3d504a052f90758787aab9b590b3))
* **tgiann-core:** the globals the admin lib's modules define are defined in scripts that load it ([2ecbdab](https://github.com/TGIANN/cfx-lua-ls/commit/2ecbdab3b4bd36630559db6e8433216a0090cdb2))
* **tlua:** a class field written with a cast reads as that type wherever it is read ([bf66ba1](https://github.com/TGIANN/cfx-lua-ls/commit/bf66ba1795c7e7d9c3a50ded5f885be2af1dac83))
* **tlua:** a class value fits an interface that its fields satisfy ([f05c6cb](https://github.com/TGIANN/cfx-lua-ls/commit/f05c6cb7276f71ea98c6465e343b6010b4f24081))
* **tlua:** a field a module writes under a ---[@type](https://github.com/type) keeps that type for importers ([757f2e8](https://github.com/TGIANN/cfx-lua-ls/commit/757f2e80d54d55fb4de0ddcfd207cda65ea1bce4))
* **tlua:** a field written 'as const' takes its literal for later writes ([78593b5](https://github.com/TGIANN/cfx-lua-ls/commit/78593b5b55e46459e40f785ea852f71b5e66f09e))
* **tlua:** a field written with a cast takes only that type in later writes ([99e1758](https://github.com/TGIANN/cfx-lua-ls/commit/99e175853a7fb5bc167390b31e333318587d19bd))
* **tlua:** a module constructor field typed by a cast keeps its type in importers ([77d75c1](https://github.com/TGIANN/cfx-lua-ls/commit/77d75c184b848aaba6108c1612e1ff0bdcb61ee1))
* **tlua:** a module field written by name with a cast or a type tag is typed and declared in importers ([82c7f4b](https://github.com/TGIANN/cfx-lua-ls/commit/82c7f4ba5e6639104818c6b1b54eb708e3723592))
* **tlua:** a module's exports built from its own imports are typed for its importers ([be864eb](https://github.com/TGIANN/cfx-lua-ls/commit/be864eb1d5fe5057d36e251579f581efbbd70976))
* **tlua:** a module's typeof alias and export types see other files' function signatures ([b436d3b](https://github.com/TGIANN/cfx-lua-ls/commit/b436d3b9313b2aca8e0d47cae7645b9e5b90c0bc))
* **tlua:** an alias's typeof is resolved in its own file, so other resources see the value's type ([c69c947](https://github.com/TGIANN/cfx-lua-ls/commit/c69c947753deeb7e166ee8f37e57d8e5aa243a43))
* **tlua:** an export local function keeps its signature in the module summary ([97ee926](https://github.com/TGIANN/cfx-lua-ls/commit/97ee92612fd069e66d27dcdc0ff3c60be8d87ce9))
* **tlua:** import-order counts a read inside a local function the file's top level calls ([811cdbd](https://github.com/TGIANN/cfx-lua-ls/commit/811cdbd3c3a5ae91e2f738e7ccbee175298df094))
* **tlua:** module typing reads other files' aliases as written, so the result does not depend on thread timing ([905fa87](https://github.com/TGIANN/cfx-lua-ls/commit/905fa87356c89312667188482fe43d790df57398))
* **tlua:** typeof of a module table skips a function named deeper than its field ([078b918](https://github.com/TGIANN/cfx-lua-ls/commit/078b918fddbf29d3f1110cd5dd198df2d6ebad60))
* **tlua:** typeof of a table built in steps has the fields the file writes on it by name ([aea7c13](https://github.com/TGIANN/cfx-lua-ls/commit/aea7c137bda89c6b943cbfec9c9b55aa8492f377))
* **tlua:** typeof of a table reads a field holding a local function as its signature ([946c9de](https://github.com/TGIANN/cfx-lua-ls/commit/946c9de43ebe87d30424966c8bf4d679b15cff19))
* **types:** a .tlua class table cast from a constructor sees its interface's private members in its methods ([71743ef](https://github.com/TGIANN/cfx-lua-ls/commit/71743ef5050ce49e8cc4a34427493553b8b49044))
* **types:** a .tlua class table cast to an interface carries the interface's members to other files and resources; a write on it stays an injection ([7f6eda4](https://github.com/TGIANN/cfx-lua-ls/commit/7f6eda4b22ffad86ad2ae4647476a31ef43b6ca5))
* **types:** a .tlua class table is found by its first cast table write, indexed once per file ([a426565](https://github.com/TGIANN/cfx-lua-ls/commit/a426565a99aadd8105b2b3dd7d516ca0e9c1445b))
* **types:** a .tlua export function keeps its return type and arity where its own module calls it ([6bbfb15](https://github.com/TGIANN/cfx-lua-ls/commit/6bbfb1528a1d691e0e57f6bb56c5b68e4509aa12))
* **types:** a .tlua function given as an argument checks its returns against its own return type ([2e116e6](https://github.com/TGIANN/cfx-lua-ls/commit/2e116e65f2e20ffcf57316c3349437acc41858bf))
* **types:** a basic-typed parameter given to a global does not type it in other files; only a literal does ([7484045](https://github.com/TGIANN/cfx-lua-ls/commit/7484045a8f2146f526e8db8c15fdf7d0c9feff5c))
* **types:** a boolean field read's mismatch message names boolean, not true ([b11c7a0](https://github.com/TGIANN/cfx-lua-ls/commit/b11c7a0edc09e06b5bcce7ab36a1dfe6dd0f360e))
* **types:** a call given the table starts a field's flow from its declared type ([f4547ae](https://github.com/TGIANN/cfx-lua-ls/commit/f4547ae04ab6348b1befab18c34dd2474cb4dcd3))
* **types:** a call through a local holding a library function returns what the function does ([e1431fc](https://github.com/TGIANN/cfx-lua-ls/commit/e1431fce7cb9abb903b042f4c36e8820ff0bc2c9))
* **types:** a class and an interface of one name in a file merge as an interface ([8fb9a1a](https://github.com/TGIANN/cfx-lua-ls/commit/8fb9a1acd1c8ec3520b90726e2d798731b685aaa))
* **types:** a class fits an interface only when its optional fields fit and an all-optional one shares a field ([d671dc6](https://github.com/TGIANN/cfx-lua-ls/commit/d671dc643bd51e10c0fbd68abf0be36690927b89))
* **types:** a class over a basic type or file* is no table for type() ([48b3d07](https://github.com/TGIANN/cfx-lua-ls/commit/48b3d07cdabe23e7f7f0a1cfe717474e94cb3171))
* **types:** a class table cast elsewhere is not one of its interface's files; a ---[@class](https://github.com/class) above a cast table keeps it open ([c219460](https://github.com/TGIANN/cfx-lua-ls/commit/c21946063abc1030491809f7301c2488849ea541))
* **types:** a class the named resources each declare part of is merged ([a95832a](https://github.com/TGIANN/cfx-lua-ls/commit/a95832a17a206748baee8ad3f2b41d1f1b6767a9))
* **types:** a concatenation of a string literal union is a string ([590b8e5](https://github.com/TGIANN/cfx-lua-ls/commit/590b8e5d988a926168925edfcf8deef6ea13c7b2))
* **types:** a constructor field given a documented name is weighed as an assignment weighs it ([d1fe3e3](https://github.com/TGIANN/cfx-lua-ls/commit/d1fe3e3414ede06e77d71eef94f778c0e580cbc5))
* **types:** a constructor field never written again is checked by its value's type ([00a26d0](https://github.com/TGIANN/cfx-lua-ls/commit/00a26d01062cb08622d2fe7aa2ae4ee6332429a3))
* **types:** a declared export wins for calls through a local holding the proxy ([e5d8275](https://github.com/TGIANN/cfx-lua-ls/commit/e5d8275389b52afcc593a225f16101a2768de976))
* **types:** a do block's statements say what it does to a local, in every branch walk ([097c695](https://github.com/TGIANN/cfx-lua-ls/commit/097c695b67ad86b3ed7f4643efb5fc01dbdbed90))
* **types:** a doc-typed string map's value read by name is checked as its bracket read is ([6bce2ad](https://github.com/TGIANN/cfx-lua-ls/commit/6bce2ad4e90b6dc7d44ef179be8d44185cd088e8))
* **types:** a dot call on a value of a class another file binds takes the function's signature ([5fb66b2](https://github.com/TGIANN/cfx-lua-ls/commit/5fb66b21a278fc13a07b9d58f125c47907ff74d7))
* **types:** a failed table test drops classes but not the runtime's vectors ([3038490](https://github.com/TGIANN/cfx-lua-ls/commit/30384906e5f72020adedc87585fbc5686a60c7f0))
* **types:** a field an exported table's constructor declares is checked in importers as in the module ([6ffc2de](https://github.com/TGIANN/cfx-lua-ls/commit/6ffc2de202b0e6e55df6e3d8c9746eb58dfac96b))
* **types:** a field another file writes on a class from a local of its own keeps that local's type ([1ffc25b](https://github.com/TGIANN/cfx-lua-ls/commit/1ffc25b91970c0fca422c9d3f8e6fc58d288faae))
* **types:** a field guard also narrows its branch, and a yield ends it for a runtime-set field ([74da818](https://github.com/TGIANN/cfx-lua-ls/commit/74da818ae1539d44f22fcf139b3f414acc8f5f4b))
* **types:** a field of a local set to a doc-typed value is weighed as the value's ([0fdf7ff](https://github.com/TGIANN/cfx-lua-ls/commit/0fdf7fffe79a2cce655e01853cdfbdc2586d1db8))
* **types:** a field of what a call returns is weighed as the call is ([2879a69](https://github.com/TGIANN/cfx-lua-ls/commit/2879a69b35ce681326d20196bfe9e8be0d5d028b))
* **types:** a field read follows the writes and tests of the statements before it ([640fada](https://github.com/TGIANN/cfx-lua-ls/commit/640fada72e8fa5f31233e6c45ae023876a203a8f))
* **types:** a field read in a loop's condition keeps the field's declared type ([91bdd3e](https://github.com/TGIANN/cfx-lua-ls/commit/91bdd3ea7ff2d88c53c007e269eae316285add32))
* **types:** a field read through a local that names a table local keeps its type ([dc3b3bf](https://github.com/TGIANN/cfx-lua-ls/commit/dc3b3bf39b196c47c3b0da48cc5a0d3b72c02bda))
* **types:** a field write a goto may skip does not count for the class shape ([8687bd2](https://github.com/TGIANN/cfx-lua-ls/commit/8687bd26efb27cc6e44ae520f75f0353cd99964f))
* **types:** a field write counts for a table's class shape only in a block around the call ([1ce91aa](https://github.com/TGIANN/cfx-lua-ls/commit/1ce91aa8f24eae426e153c0ff6b07d3d6b80690c))
* **types:** a field write with its own type declares the field and is not checked against another declaration ([51fb963](https://github.com/TGIANN/cfx-lua-ls/commit/51fb9631e9a25e903a14eebf16926cdee3bcfaa6))
* **types:** a field written in a do block or a repeat body before the call counts for the class shape ([557b03a](https://github.com/TGIANN/cfx-lua-ls/commit/557b03a8741ee27520abc85958e2c8ee7810a799))
* **types:** a field written on a .tlua class table is undefined where another file reads it ([2240736](https://github.com/TGIANN/cfx-lua-ls/commit/2240736db604292cb1b64e6503f9a29e3911afbf))
* **types:** a function another file writes on a global table, read as a value, has its signature ([b7a0f8d](https://github.com/TGIANN/cfx-lua-ls/commit/b7a0f8d6bac0d0dd072143d075871ffddbf9411a))
* **types:** a function another file writes on its class reads as that function ([d06211f](https://github.com/TGIANN/cfx-lua-ls/commit/d06211f3b8e2fd686a709cae458a953c4e139e61))
* **types:** a function given by name to a fun-typed field is checked against it ([8e655d3](https://github.com/TGIANN/cfx-lua-ls/commit/8e655d3e77c9cc3ebcdb1a59093dda85d84513f5))
* **types:** a function named deeper than one field is no field write of its root table ([87b47b8](https://github.com/TGIANN/cfx-lua-ls/commit/87b47b8f71b00e8b476cdbf20d548798ac871c88))
* **types:** a global a doc types is weighed as doc-typed in a sent table ([c555d11](https://github.com/TGIANN/cfx-lua-ls/commit/c555d1145cac2c371dbfeb62c914cc84d381e0a3))
* **types:** a global another file binds to a class carries that class, its methods and fields in every file ([260a083](https://github.com/TGIANN/cfx-lua-ls/commit/260a0839ae49cac805a2ef78b18ab67d1bd4f83a))
* **types:** a global is narrowed by a guard that leaves and by a typed write before its read ([92896ad](https://github.com/TGIANN/cfx-lua-ls/commit/92896ad24655f84e9bdb6a09efeec4f54f5480be))
* **types:** a global is narrowed by the parts of an and, by G ~= nil and in G and f(G) ([f5af6a1](https://github.com/TGIANN/cfx-lua-ls/commit/f5af6a1719699d7526ee00fd085b2c74f861cdb0))
* **types:** a global other files set from calls or literals has that type where it is read ([cf4d3c4](https://github.com/TGIANN/cfx-lua-ls/commit/cf4d3c4d3fc616d293e1d55e9043c67e86fa5bcb))
* **types:** a global the file sets once to a constructor is looped and read as a local one ([ed9b884](https://github.com/TGIANN/cfx-lua-ls/commit/ed9b88407df5e2e18afdc3febbf372dd27491e99))
* **types:** a global's cast is found from the file's cast names, read once, with any spacing ([ec8f005](https://github.com/TGIANN/cfx-lua-ls/commit/ec8f0055364e8782310191d70ed7fde0e6ad4725))
* **types:** a global's constructor is read as a local one only when no other file writes it ([09bf617](https://github.com/TGIANN/cfx-lua-ls/commit/09bf617aaf165b337af62e46649165e98cbc7c97))
* **types:** a global's field a library plugin types is doc-typed ([d8d9a95](https://github.com/TGIANN/cfx-lua-ls/commit/d8d9a9525aef9915ee0676f447bf4e934789d8e5))
* **types:** a global's guards are found from its writes and tests, and a compound assignment ends them ([085b938](https://github.com/TGIANN/cfx-lua-ls/commit/085b93806d685da114e92466e8ec46e58d6a012a))
* **types:** a goto counts against a field write only when it may skip it, in the same function ([1b15ae6](https://github.com/TGIANN/cfx-lua-ls/commit/1b15ae602053e05af3ef3016f9d014420c56f01f))
* **types:** a goto goes to the label of its name in a block around it ([9d5ee56](https://github.com/TGIANN/cfx-lua-ls/commit/9d5ee56c72a19790f34792f630472d794e7b8d02))
* **types:** a goto stays in a loop when its label is visible there, by Lua's block rule ([ac36f11](https://github.com/TGIANN/cfx-lua-ls/commit/ac36f114be3a419764f7453dbd11c8be5bc042a1))
* **types:** a goto to a label inside the loop does not leave it ([652e64b](https://github.com/TGIANN/cfx-lua-ls/commit/652e64b8d24caf0ce99c2449944635faf3a37f8f))
* **types:** a guard holds past an if that only narrows the local ([c46ec86](https://github.com/TGIANN/cfx-lua-ls/commit/c46ec860933242c4b06d3ab707739bcd83910fc9))
* **types:** a guard on a global's field narrows its later reads ([9b8e890](https://github.com/TGIANN/cfx-lua-ls/commit/9b8e89022f03a3cca1c5c5c9e32d640b7e99bd39))
* **types:** a guard's leaving branch and a thread's wait do not end a field's narrowing ([d958972](https://github.com/TGIANN/cfx-lua-ls/commit/d958972254d39253024c9e7a0d32fd53c9b80841))
* **types:** a list written in the loop gives its strings their literal types ([71908ad](https://github.com/TGIANN/cfx-lua-ls/commit/71908ad190cbbd763c32a17cab7f0a036d8a8148))
* **types:** a local an import declares is the module's own local, also when another resource reaches it through an export ([5b16a2d](https://github.com/TGIANN/cfx-lua-ls/commit/5b16a2dcfad521e9c142d4d2b592ec4b4d21d5c8))
* **types:** a local changed by += adds its value to the table, and only pairs or next loops give keys it has ([bffb2d1](https://github.com/TGIANN/cfx-lua-ls/commit/bffb2d1e57ec99659c46930036f53167d3ae1dde))
* **types:** a local declared by a cast (Class('C') as C) is that type in the workspace summary, so a global built from it reaches other files ([c6da65e](https://github.com/TGIANN/cfx-lua-ls/commit/c6da65eecf9c7be4ea4e34b6ed266fe5c0d552ec))
* **types:** a local ending in or nil is tested as its left side ([b596f3d](https://github.com/TGIANN/cfx-lua-ls/commit/b596f3d56f1e6ac5e9e684f9e29e9cd987e01552))
* **types:** a local function given a cast table is a class table too ([57c1ab4](https://github.com/TGIANN/cfx-lua-ls/commit/57c1ab492e66e9d6cb6e182186f937e76e22105b))
* **types:** a local function given by name to a library or plugin function takes its callback type ([130db89](https://github.com/TGIANN/cfx-lua-ls/commit/130db899374075550e3620926ce96ad3ce3e968d))
* **types:** a local or loop variable never assigned again is checked by its value's type ([ea50787](https://github.com/TGIANN/cfx-lua-ls/commit/ea50787a679058a33e542e249ee528111e5fa551))
* **types:** a local still being widened counts as an unfinished answer ([5615d78](https://github.com/TGIANN/cfx-lua-ls/commit/5615d78b3d1773506f1726b0b02d2feb7ced34dc))
* **types:** a local table's function field, in its constructor or by t.f = function, checks its arguments ([c3ae6de](https://github.com/TGIANN/cfx-lua-ls/commit/c3ae6def7f7dbadc61bdb43f394e67c2016a49e1))
* **types:** a long and-chain test of a global is walked without recursion ([bc90ba1](https://github.com/TGIANN/cfx-lua-ls/commit/bc90ba12d7b39b7f1fc95363794b7080f8ad8e92))
* **types:** a look back that met an unfinished answer is not kept for other reads ([1ef6636](https://github.com/TGIANN/cfx-lua-ls/commit/1ef6636fc5987cf77af24428a1602153b367735a))
* **types:** a loop over x or {} with x a list or nil reads the list's items ([69d99cd](https://github.com/TGIANN/cfx-lua-ls/commit/69d99cdb53b042bc03a4b7ba20061cacd5b08ec9))
* **types:** a loop that may run no time reaches a body's end for the return fix and another file's nil; call arguments naming a local are indexed once ([d05fb61](https://github.com/TGIANN/cfx-lua-ls/commit/d05fb6131d289ea3381b49c44c989b38a1cccd8d))
* **types:** a method a third file writes on a class's table is the class's ([7b92497](https://github.com/TGIANN/cfx-lua-ls/commit/7b924976fbad44e621390372d6e875ccdd3681b6))
* **types:** a method of a local given a class value in another file resolves to the class's member ([6566297](https://github.com/TGIANN/cfx-lua-ls/commit/65662972912f16b264afa297c8290bff52aa6646))
* **types:** a method written through import * as implements the class table's interface member ([18096da](https://github.com/TGIANN/cfx-lua-ls/commit/18096da2d75a71fc29506f4ea727a5bc2db37370))
* **types:** a method's overloads pick the return of a colon call in its own file ([1c78a2f](https://github.com/TGIANN/cfx-lua-ls/commit/1c78a2fda69a7667e2e696dc65cc24a344165b3d))
* **types:** a module table given where an interface is expected is checked by its fields ([5c588db](https://github.com/TGIANN/cfx-lua-ls/commit/5c588db64be2a23e3397d3af8c65808c9658a67c))
* **types:** a module table passed to a call is not checked for missing interface fields ([529d06f](https://github.com/TGIANN/cfx-lua-ls/commit/529d06f7440e3d8d00db80b1c8a6d39afad0fb68))
* **types:** a native call takes the native of the file's game and side ([0b95616](https://github.com/TGIANN/cfx-lua-ls/commit/0b95616128382329f501de6770db3394fe26473e))
* **types:** a native's BOOL results follow use_experimental_fxv2_oal ([6dbee15](https://github.com/TGIANN/cfx-lua-ls/commit/6dbee15bcd7322d439905baa2090a19654a05b31))
* **types:** a plugin-typed global field is doc-typed only where the read takes the plugin's type ([35c5c4f](https://github.com/TGIANN/cfx-lua-ls/commit/35c5c4f1d6bfee0fef147107cb82939638605d86))
* **types:** a refill in a nested block of the branch that saw nil counts only when the branch leaves no nil ([0a7346f](https://github.com/TGIANN/cfx-lua-ls/commit/0a7346f48925eafba899e5fa77d3cf53fd784f44))
* **types:** a refill in the branch that saw nil holds after an if with elseif or else branches ([fd8467e](https://github.com/TGIANN/cfx-lua-ls/commit/fd8467e6d4afd6cf1259e361ffef997c3a574170))
* **types:** a refill inside a do block of the branch that saw nil fills it ([84cabf8](https://github.com/TGIANN/cfx-lua-ls/commit/84cabf8a8e4852e761f7d4873d296ab1368a21e7))
* **types:** a repeat body that cannot finish ends the function, a goto may leave a while true ([014cdad](https://github.com/TGIANN/cfx-lua-ls/commit/014cdad9969f7356c269e438ff2aacebf58c932b))
* **types:** a resource's export proxy is a table ([d14f8e0](https://github.com/TGIANN/cfx-lua-ls/commit/d14f8e01486b2548a06ae574e94c547ddf069dbb))
* **types:** a shared file's IsDuplicityVersion branches are checked as their side ([a1af6ba](https://github.com/TGIANN/cfx-lua-ls/commit/a1af6baf6f26c6db707313c7eca935b84590cc1b))
* **types:** a shared file's native call returns what either side's gives ([4de32af](https://github.com/TGIANN/cfx-lua-ls/commit/4de32afcd5fd81ac756e243a2b9c1b1c9e560fd1))
* **types:** a shared native is typed by the bridge only where both sides agree ([7ff81dc](https://github.com/TGIANN/cfx-lua-ls/commit/7ff81dcc89a416e73732519ed17c5f32c5fa2ba0))
* **types:** a sibling return holds only what the returns that fit its test give ([016eade](https://github.com/TGIANN/cfx-lua-ls/commit/016eadebb8abf7b31b0d69ad2e208cf59d848043))
* **types:** a sibling return of an alias type keeps the alias's values ([a3cd97e](https://github.com/TGIANN/cfx-lua-ls/commit/a3cd97e42d9395af6df3263340bb5628afb5c3c6))
* **types:** a table constructor read with a computed string or any key gives the values its keys hold ([a1195b8](https://github.com/TGIANN/cfx-lua-ls/commit/a1195b8f34866ebb743ce6e169d3db57a4332e3c))
* **types:** a table filled by name after its constructor fits a class parameter ([cbcd6e8](https://github.com/TGIANN/cfx-lua-ls/commit/cbcd6e8ff6c8ccbbb3245f6fc9241c13befcc3a5))
* **types:** a table is closed only when no code can give it other keys: self writes count, any call but a reading one opens it ([1ff1689](https://github.com/TGIANN/cfx-lua-ls/commit/1ff1689025d8092f9238020c284646db818c6529))
* **types:** a table read while its writes are collected gets an unknown part, not the constructor alone ([48b07d4](https://github.com/TGIANN/cfx-lua-ls/commit/48b07d40b75cb3798e9633a9456197bfac9689e6))
* **types:** a typed local another function writes is weighed by its declared type ([7d2e379](https://github.com/TGIANN/cfx-lua-ls/commit/7d2e3798f5dc69a7a7bb014d514a3d9a903a4026))
* **types:** a typed local given a table constructor keeps its declared type ([59bcf2a](https://github.com/TGIANN/cfx-lua-ls/commit/59bcf2ac358bdede2d7a85f0b600111fb154eecb))
* **types:** a write to a field a ---[@type](https://github.com/type) or a cast declares on a plain table is checked against it, a global's in every file ([a5cd71b](https://github.com/TGIANN/cfx-lua-ls/commit/a5cd71bf2891c434109431cb04571718fa7e7233))
* **types:** a written field type that is only nil is any; a module's context read from its manifest ([f27e201](https://github.com/TGIANN/cfx-lua-ls/commit/f27e20105f50883ac57f61b1d24392fbe4562638))
* **types:** after an if, only the branches that fall through ran, each with its condition held ([4a5396e](https://github.com/TGIANN/cfx-lua-ls/commit/4a5396e42fee409bd57c9b2da38137d651ea91e6))
* **types:** an alias of typeof closes the shape; a table built in steps is closed ([b39be15](https://github.com/TGIANN/cfx-lua-ls/commit/b39be15a964de2b4cca6fd6a6f82b3c30c4abf6b))
* **types:** an alias only the exporting resource declares reaches its callers ([fc6584f](https://github.com/TGIANN/cfx-lua-ls/commit/fc6584f1cf9948cbebdb4125cc7464d0a60d8e19))
* **types:** an answer met while still being worked out is not kept by those worked out through it ([641bd3e](https://github.com/TGIANN/cfx-lua-ls/commit/641bd3ec530d20f33152a2790156648b48d9ccd9))
* **types:** an empty table after or adds nothing to a table type ([c2f1ed4](https://github.com/TGIANN/cfx-lua-ls/commit/c2f1ed49431c4d5f66ea474b76b1c1c040c28d95))
* **types:** an exported ---[@class](https://github.com/class) table is its class in importers, and importers see the classes of what they import ([15af564](https://github.com/TGIANN/cfx-lua-ls/commit/15af564e59b70d708d0c8336763e01eccb903dad))
* **types:** an exported table carries the fields its module writes on it ([e4a724d](https://github.com/TGIANN/cfx-lua-ls/commit/e4a724d959e39cd6d2e789e888f82e9af6b59c6c))
* **types:** an exported table's constructor fields keep their own ---[@type](https://github.com/type) ([8a80be3](https://github.com/TGIANN/cfx-lua-ls/commit/8a80be3a114c4778fe78e1f75e896f274cd2b7f7))
* **types:** an exported table's field holding a local function carries its signature ([c9d4f8f](https://github.com/TGIANN/cfx-lua-ls/commit/c9d4f8fb3c7ee72a953e1dea4486956ba127bd35))
* **types:** an if writing its branches ends with those writes when its conditions test a sibling ([9bc8316](https://github.com/TGIANN/cfx-lua-ls/commit/9bc83169b170ff36f24c6e1b6bf477bc076f0b1c))
* **types:** an imported function with no written return type returns what its body returns ([b3d77da](https://github.com/TGIANN/cfx-lua-ls/commit/b3d77da967af0b191708865cf8a1a9795e5cb6ca))
* **types:** an indexed type names another file's written class member, and a value it types is called as that function ([93381e8](https://github.com/TGIANN/cfx-lua-ls/commit/93381e81b9a685f79ff1ea698df4ac141f206d61))
* **types:** an interface fit cut by the depth limit is not kept for the pair ([26ba170](https://github.com/TGIANN/cfx-lua-ls/commit/26ba17046950690ffd9982e92d9f93ee52b0c317))
* **types:** an undocumented return of another file's documented function is unknown, not nothing ([ee73d8f](https://github.com/TGIANN/cfx-lua-ls/commit/ee73d8fe1177a2515c051eb00472d620dc42915e))
* **types:** an upvalue written before its read in the read's function is followed there ([a618fad](https://github.com/TGIANN/cfx-lua-ls/commit/a618fadc737965fe825248dfef77c1c0d75a1ed7))
* **types:** an upvalue's narrowing is followed only after a write that always runs before the read ([d16a1a6](https://github.com/TGIANN/cfx-lua-ls/commit/d16a1a6bb814b873446a77290b56def545ce17f6))
* **types:** another file's documented method binds its generic from the receiver before the member's bare type ([a41faa9](https://github.com/TGIANN/cfx-lua-ls/commit/a41faa988639bde7e185d42ca9a94552edd67246))
* **types:** another file's function with overloads is picked by its documented parameters, not by the nil tests of its body ([e743f7c](https://github.com/TGIANN/cfx-lua-ls/commit/e743f7c85f6675a6f686e8015930da85641caa0f))
* **types:** calls through a local set once inside a function are typed ([45e57db](https://github.com/TGIANN/cfx-lua-ls/commit/45e57dbaa2230f570ae3dd3554341bd786733b0a))
* **types:** calls through same-named locals set once are keyed by declaration ([6b836cc](https://github.com/TGIANN/cfx-lua-ls/commit/6b836ccc390de334efc0324c27f72043ee93f3f4))
* **types:** class members written as a named function are typed ([7c1af42](https://github.com/TGIANN/cfx-lua-ls/commit/7c1af427447910ceb300b53ce577ae14c7971796))
* **types:** every .tlua module's exports are typed in its own context ([e190dd4](https://github.com/TGIANN/cfx-lua-ls/commit/e190dd401f713b00de62b0ad2aad515519f1b166))
* **types:** exports[GetCurrentResourceName()] and cache.resource reach the resource's own exports ([69a06dc](https://github.com/TGIANN/cfx-lua-ls/commit/69a06dc3baf90b6c06bc20bb65159783433da5e3))
* **types:** exports[RES] with a local holding the resource name resolves as exports['res'] ([1b01ce1](https://github.com/TGIANN/cfx-lua-ls/commit/1b01ce151fd9781ffc19b06f26104a69ee6869ab))
* **types:** inject-field checks writes on a path of names, and a field written here keeps what other files declare ([1c6ed32](https://github.com/TGIANN/cfx-lua-ls/commit/1c6ed320814316c9bdd89f7e2e99ca46addd6e22))
* **types:** library tables, their fields and CfxLua's io.readdir have types ([3a46607](https://github.com/TGIANN/cfx-lua-ls/commit/3a46607430628617c3e30992fb078ba5cad1b57f))
* **types:** missing-return-type and implicit-any take a signature from ---[@vararg](https://github.com/vararg), the class and a callback passed by name; the fix counts the body's end ([1f24092](https://github.com/TGIANN/cfx-lua-ls/commit/1f2409263fb704b6d054bfb510520d6c662bfef7))
* **types:** nil for an optional overload parameter keeps the overload ([eacaf76](https://github.com/TGIANN/cfx-lua-ls/commit/eacaf76ba75dd6ec81d010bd61c42ac1f43b2a0c))
* **types:** no global is known to be written only here while a file of the resource cannot be read ([b52b39c](https://github.com/TGIANN/cfx-lua-ls/commit/b52b39c292655a7cd0e060d30e578102bd5e1cd3))
* **types:** obj:m(cb) on a member typed fun(self, ...) with no body in the file types the callback past the object ([9205fe9](https://github.com/TGIANN/cfx-lua-ls/commit/9205fe9d0bcd79468603bdb6ed72a135e4701427))
* **types:** only a local is a class table, not a parameter given a cast table ([db312d3](https://github.com/TGIANN/cfx-lua-ls/commit/db312d348b0eb0451da6fb354fcf4d86fe933eb6))
* **types:** only an interface is a structural shape, a class with methods misses a weak one, each pair checked once ([8404bd6](https://github.com/TGIANN/cfx-lua-ls/commit/8404bd6a5b6f43f0f447b23dbbc1fb64fda83a38))
* **types:** pairs and ipairs over a list or record written on a table field give its key and value types ([ba61daf](https://github.com/TGIANN/cfx-lua-ls/commit/ba61daf49544d31c17b035d15430871ef85682c7))
* **types:** reads that stand for any of a constructor's values take the fields the file writes into it later ([1f2b4b5](https://github.com/TGIANN/cfx-lua-ls/commit/1f2b4b5421923d1df197d19b7c73b20e8bcabdf2))
* **types:** RedM natives follow the typed bridge from RedM's native definitions ([dfc0524](https://github.com/TGIANN/cfx-lua-ls/commit/dfc05240b5b9d4147b99839df06caef23177d4b8))
* **types:** sending a table or using it as a metatable keeps it closed; a method of a nested table writes on that table ([d78d28f](https://github.com/TGIANN/cfx-lua-ls/commit/d78d28f2cdb530826615dc8a795a6e749eb8b0bf))
* **types:** setmetatable(obj, M) leaves M checked everywhere; a local named like a reading call opens a table ([1ee134d](https://github.com/TGIANN/cfx-lua-ls/commit/1ee134da7d148bbdd39f1a815f38dc734d193520))
* **types:** table writes are matched by the global's name, kept per table, and add nothing the table already holds ([cd485db](https://github.com/TGIANN/cfx-lua-ls/commit/cd485dbe6c971f2ef1cc9a024abeebfb2b785aa1))
* **types:** the exports check reads the node kind before walking to its first token ([4044d67](https://github.com/TGIANN/cfx-lua-ls/commit/4044d67034da3e84389f210b8d2720c35635a6ff))
* **types:** the implements check runs under the strict profile only, as the other shape checks ([a71bf28](https://github.com/TGIANN/cfx-lua-ls/commit/a71bf288707935c6efe9d1665aa6b3080653932f))
* **types:** the native bridge is asked only for a typed native, of the file's game ([78a1dab](https://github.com/TGIANN/cfx-lua-ls/commit/78a1dabcb7d4ccb78c0f42d8994a5f432f6329c3))
* **types:** types a far class's written functions return are visible to callers that never name them ([1e9d543](https://github.com/TGIANN/cfx-lua-ls/commit/1e9d543f04b9355338b8b73931d7b6aa3c17e830))
* **types:** values past a library function's listed returns are its ...-type, not nil ([3155f80](https://github.com/TGIANN/cfx-lua-ls/commit/3155f80962e9ec173998828180a8d4f086664647))
* **types:** written types and an unknown side's natives follow the file's context ([c06b247](https://github.com/TGIANN/cfx-lua-ls/commit/c06b2476126c5026b0032fbd5843a7f5e947f1a9))
* **types:** x in 'type(x) == t and f(x) or x' is narrowed when f(x) is never falsy ([559f27a](https://github.com/TGIANN/cfx-lua-ls/commit/559f27ac671b13ac408c9e23fc3e932457f1040b))
* **workspace:** a file takes its own side's declarations of a class ([03f477f](https://github.com/TGIANN/cfx-lua-ls/commit/03f477f03ab38e6b085fd8a6c68284f4c29e7098))
* **workspace:** every folder walk reads one sorted listing, folded one character to one as NTFS does ([8d8befc](https://github.com/TGIANN/cfx-lua-ls/commit/8d8befc56e32e10f809f4c75c0dce0cd9e2cea97))
* **workspace:** folders are walked in name order on every file system ([619b632](https://github.com/TGIANN/cfx-lua-ls/commit/619b6324f70dca7ec03b56e85f9661f8c1c41a06))


### Performance

* find tokens by offset with a binary search in every per-item lookup ([b3d53e1](https://github.com/TGIANN/cfx-lua-ls/commit/b3d53e13f75279dcb63a45e7b8d1ff718528f076))
* **lsp:** requests on one text of the open file share its summary ([568d09b](https://github.com/TGIANN/cfx-lua-ls/commit/568d09bbb66ecfa64d9f5991edab4f7a1d3ec09f))
* **types:** a read of a local function stops looking back at its own statement ([e047d1c](https://github.com/TGIANN/cfx-lua-ls/commit/e047d1c3999fcacd128de9bfb3884d24e74bbc05))
* **types:** a read reuses the look back of the statement before it ([6398e02](https://github.com/TGIANN/cfx-lua-ls/commit/6398e02d206250cffedab77a6c25273b1e9e4866))
* **types:** field writes on a name are collected once per file instead of per read ([55693d8](https://github.com/TGIANN/cfx-lua-ls/commit/55693d85b598fc7d93d7825ffd9257c8e5a1f96c))
* **types:** yields are grouped by their function once per file ([5e736b8](https://github.com/TGIANN/cfx-lua-ls/commit/5e736b87a6f614288a7695d92276733f509a356d))


### Code Refactoring

* **types:** a file's field checks and sent-value checks build one engine alike ([6b061b8](https://github.com/TGIANN/cfx-lua-ls/commit/6b061b82459352a8e89186cfce06ebf576d49c3e))
* **types:** drop the built-in name filter of the cast class bind, no case shows it ([d3b2dd5](https://github.com/TGIANN/cfx-lua-ls/commit/d3b2dd5f6c2f605b1b73270ff160925697d8574d))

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
