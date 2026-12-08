# emmylua-to-ts2lua

This tool converts EmmyLua-style annotations (e.g. for [LuaLS](https://luals.github.io/wiki/annotations/) or [emmylua-analyzer-rust](https://github.com/EmmyLuaLs/emmylua-analyzer-rust/blob/a8bea03d94cc6c0f8cad9105f92aa68e229e6c76/docs/emmylua_doc/annotations_EN/README.md)) to [typescript2lua](https://typescripttolua.github.io/) definitions (`.d.ts`).

Most of this code was LLM generated. It uses [emmylua-analyzer-rust](https://github.com/EmmyLuaLs/emmylua-analyzer-rust) for parsing and analyzing the code. Only the translation to TypeScript is custom. It is specifically designed to handle [Chatterino](https://github.com/Chatterino/chatterino2)'s meta files.

## Usage

```console
emmylua-to-ts2lua path/to/workspace -o defs.d.ts
```

See `emmylua-to-ts2lua --help` for more info.

### Example

**globals.lua** (Input)

```lua
---@meta _

a_namespace = {}

---@class TableSchema
---@field foo string
---@field bar {a: number}

---@param a TableSchema
---@param b table<string, boolean>
---@return string
function a_namespace.foo(a, b) end
```

**defs.d.ts** (Output)

```ts
/** @noSelfInFile */

declare interface TableSchema {
  foo: string;
  bar: { a: number };
}

declare namespace a_namespace {
  function foo(a: TableSchema, b: Record<string, boolean>): string;
}
```

## Building

Clone the repo and run

```sh
# Build in debug mode
cargo build
# ... or install it locally
cargo install --path .
```
