use std::path::Path;

use emmylua_to_ts2lua::{convert_workspace, convert_workspace_to_file};
use tempfile::TempDir;

#[test]
fn converts_workspace_without_emmyrc() {
    let dir = TempDir::new().expect("create temp dir");
    std::fs::write(
        dir.path().join("api.lua"),
        r#"---@meta _

---@enum myns.Mode
myns.Mode = {
    Fast = {}, ---@type myns.Mode.Fast
    Slow = {}, ---@type myns.Mode.Slow
}

---@enum myns.Flags
myns.Flags = {
    None = 0,
    Read = 0,
}

---@class myns.Base
---@field kind "base"

---@class myns.Derived : myns.Base
---@field kind "derived"
---@field name? string
---@field tag? string|nil
myns.Derived = {}

---@param label string
---@param opts? { retries?: integer, headers?: table<string, string>, on_done?: fun(ok: boolean) }
---@return myns.Derived
function myns.Derived.create(label, opts) end

---@param delta number
---@overload fun(self: myns.Derived, delta: number, force: boolean)
function myns.Derived:step(delta) end

---@param cb fun(msg: string)
function myns.subscribe(cb) end
"#,
    )
    .expect("write lua");

    let out_file = dir.path().join("nested").join("out.d.ts");
    convert_workspace_to_file(dir.path(), &out_file, None, None, None).expect("convert to file");
    let dts = std::fs::read_to_string(&out_file).expect("read output");

    assert!(dts.starts_with("/** @noSelfInFile */"));
    assert!(dts.contains("declare namespace myns {"));
    assert!(dts.contains("enum Mode {\n        Fast,\n        Slow,\n    }"));
    assert!(dts.contains("enum Flags {\n        None = 0,\n        Read = 0,\n    }"));
    assert!(dts.contains("interface Derived extends Omit<Base, \"kind\"> {"));
    assert!(dts.contains("name?: string;"));
    assert!(dts.contains("tag?: string | null;"));
    assert!(dts.contains("step(delta: number): void;"));
    assert!(dts.contains("step(delta: number, force: boolean): void;"));
    assert!(dts.contains("interface DerivedConstructor {"));
    assert!(dts.contains(
        "create(this: void, label: string, opts?: { headers?: Record<string, string>; on_done?: (this: void, ok: boolean) => void; retries?: number }): Derived;"
    ));
    assert!(dts.contains("var Derived: DerivedConstructor;"));
    assert!(dts.contains("function subscribe(cb: (this: void, msg: string) => void): void;"));
}

#[test]
fn converts_my_workspace_end_to_end() {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("my-workspace");
    let dts = convert_workspace(&ws, None, None, None).expect("convert my-workspace");

    assert!(dts.starts_with("/** @noSelfInFile */"));
    assert!(dts.contains("declare interface CommandContext {"));
    assert!(dts.contains("declare type QSize = [number, number];"));
    assert!(dts.contains("highlight_color?: string | null;"));
    assert!(dts.contains("declare namespace c2 {"));
    assert!(dts.contains("interface MentionElement extends Omit<TextElement, \"type\"> {"));
    assert!(dts.contains("interface LinkElement extends Omit<TextElement, \"type\"> {"));
    assert!(dts.contains("interface ModBadgeElement extends Omit<BadgeElement, \"type\"> {"));
    assert!(dts.contains("add_message(message: Message, context?: MessageContext, override_flags?: MessageFlag | null): void;"));
    assert!(dts.contains("replace_message(message: Message, replacement: Message): void;"));
    assert!(
        dts.contains(
            "replace_message(message: Message, replacement: Message, hint: number): void;"
        )
    );
    assert!(dts.contains("new: (this: void, url: string, options?: { headers?: Record<string, string>; on_binary?: (this: void, data: string) => void; on_close?: (this: void) => void; on_open?: (this: void) => void; on_text?: (this: void, data: string) => void }) => WebSocket;"));
    assert!(dts.contains("type Link = { type: LinkType; value: string };"));
    assert!(dts.contains("var windows: WindowManager;"));
    assert!(dts.contains("function register_callback(typ: EventType.CompletionRequested, func: (this: void, event: CompletionEvent) => CompletionList): void;"));
    assert!(dts.contains("/** @noResolution */\ndeclare module \"chatterino.json\" {"));
    assert!(dts.contains("function parse(input: string, opts?: { allow_comments?: boolean; allow_trailing_commas?: boolean }): any;"));
    assert!(dts.contains("function stringify(input: any, opts?: { indent_char?: string; indent_size?: number; pretty?: boolean }): string;"));
    assert!(dts.contains("null: _Dummy;"));
}

#[test]
fn errors_on_missing_workspace() {
    let err = convert_workspace(Path::new("nonexistent-workspace-12345"), None, None, None)
        .expect_err("should fail");
    assert!(err.to_string().contains("workspace path does not exist"));
}
