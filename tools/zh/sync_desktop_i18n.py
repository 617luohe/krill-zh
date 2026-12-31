#!/usr/bin/env python3
"""Regenerate crates/krill-ui/src/i18n_zh.rs from desktop-zh.json + i18n.rs catalog.

The upstream `catalog!` / `link_ui_catalog!` declarations stay untouched; this
script walks them, emits a sorted id -> Chinese lookup table, and falls back to
the English expression for any id not yet present in desktop-zh.json. Run after
merging an upstream update.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CATALOG_RS = ROOT / "crates/krill-ui/src/i18n.rs"
OUT_RS = ROOT / "crates/krill-ui/src/i18n_zh.rs"
ZH_JSON = Path(__file__).with_name("desktop-zh.json")


def skip_ws_comments(s: str, i: int) -> int:
    n = len(s)
    while i < n:
        if s[i].isspace():
            i += 1
        elif s.startswith("//", i):
            j = s.find("\n", i)
            i = n if j < 0 else j + 1
        elif s.startswith("/*", i):
            j = s.find("*/", i + 2)
            i = n if j < 0 else j + 2
        else:
            break
    return i


def read_string(s: str, i: int):
    quote = s[i]
    assert quote == '"'
    i += 1
    out = []
    while i < len(s):
        c = s[i]
        if c == '"':
            return "".join(out), i + 1
        if c == "\\":
            e = s[i + 1]
            mp = {"n": "\n", "r": "\r", "t": "\t", "\\": "\\", '"': '"', "'": "'", "0": "\0"}
            if e in mp:
                out.append(mp[e]); i += 2
            elif e == "u":
                if s[i + 2] == "{":
                    j = s.index("}", i + 2)
                    out.append(chr(int(s[i + 3:j], 16))); i = j + 1
                else:
                    out.append(chr(int(s[i + 2:i + 6], 16))); i += 6
            elif e == "\n":
                i += 2
                while i < len(s) and s[i] in " \t\r\n":
                    i += 1
            else:
                out.append(e); i += 2
        else:
            out.append(c); i += 1
    raise ValueError("unterminated string")


def read_balanced(s: str, i: int):
    open_ch = s[i]
    close_ch = ")" if open_ch == "(" else "}"
    depth = 0
    j = i
    while j < len(s):
        c = s[j]
        if c == '"':
            _, j = read_string(s, j); continue
        if s.startswith("//", j):
            k = s.find("\n", j); j = len(s) if k < 0 else k + 1; continue
        if s.startswith("/*", j):
            k = s.find("*/", j + 2); j = len(s) if k < 0 else k + 2; continue
        if c == "'":
            m = re.match(r"'(\\.|[^\\'])'", s[j:])
            if m:
                j += m.end(); continue
        if c == open_ch:
            depth += 1
        elif c == close_ch:
            depth -= 1
            if depth == 0:
                return s[i + 1:j], j + 1
        j += 1
    raise ValueError("unbalanced")


def split_top(s: str):
    parts = []
    start = 0
    i = 0
    depth = 0
    while i < len(s):
        c = s[i]
        if c == '"':
            _, i = read_string(s, i); continue
        if s.startswith("//", i):
            k = s.find("\n", i); i = len(s) if k < 0 else k + 1; continue
        if s.startswith("/*", i):
            k = s.find("*/", i + 2); i = len(s) if k < 0 else k + 2; continue
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif c == "," and depth == 0:
            parts.append(s[start:i].strip()); start = i + 1
        i += 1
    tail = s[start:].strip()
    if tail:
        parts.append(tail)
    return parts


def parse_entries(s: str, i: int, group=None):
    entries = []
    n = len(s)
    while True:
        i = skip_ws_comments(s, i)
        if i >= n:
            raise ValueError("unexpected eof")
        if s[i] == "}":
            return entries, i + 1
        if s[i] == ",":
            i += 1; continue
        m = re.match(r"[A-Za-z_][A-Za-z0-9_]*", s[i:])
        if not m:
            raise ValueError("expected key at " + repr(s[i:i + 60]))
        key = m.group(0); i += m.end()
        explicit = None
        i = skip_ws_comments(s, i)
        if i < n and s[i] == "[":
            j = s.index("]", i)
            inside = s[i + 1:j].strip()
            if inside.startswith('"'):
                explicit, _ = read_string(inside, 0)
            else:
                explicit = inside
            i = j + 1
        i = skip_ws_comments(s, i)
        if not s.startswith("=>", i):
            raise ValueError("expected => at " + repr(s[i:i + 60]))
        i += 2
        i = skip_ws_comments(s, i)
        if s[i] != "(":
            raise ValueError("expected ( at " + repr(s[i:i + 60]))
        inner, i = read_balanced(s, i)
        args = split_top(inner)
        entries.append({"group": group, "key": key, "explicit": explicit, "args": args})
        i = skip_ws_comments(s, i)
        if i < n and s[i] == ",":
            i += 1


def parse_catalog(src: str):
    out = []
    call = src.index("catalog! {")
    i = src.index("{", call) + 1
    n = len(src)
    while True:
        i = skip_ws_comments(src, i)
        if i >= n:
            raise ValueError("unexpected eof in catalog")
        if src[i] == "}":
            break
        m = re.match(r"[A-Za-z_][A-Za-z0-9_]*", src[i:])
        if not m:
            raise ValueError("expected group at " + repr(src[i:i + 60]))
        group = m.group(0); i += m.end()
        i = skip_ws_comments(src, i)
        assert src[i] == "{"
        entries, i = parse_entries(src, i + 1, group=group)
        for e in entries:
            e["id"] = e["explicit"] if e["explicit"] is not None else f"{group}.{e['key']}"
            out.append(e)
    lcall = src.index("link_ui_catalog! {")
    li = src.index("{", lcall) + 1
    entries, _ = parse_entries(src, li, group="link_ui")
    for e in entries:
        e["id"] = f"link_ui.{e['key']}"
        out.append(e)
    return out


def rust_str(text: str) -> str:
    # JSON string escaping is valid Rust after converting \uXXXX -> \u{XXXX}.
    s = json.dumps(text, ensure_ascii=False)
    return re.sub(r"\\u([0-9a-fA-F]{4})", r"\\u{\1}", s)


def safe_ident(text: str) -> str:
    return re.sub(r"[^A-Za-z0-9_]", "_", text).lower()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--report", help="write untranslated catalog ids (one per line)")
    args = ap.parse_args()

    src = CATALOG_RS.read_text(encoding="utf-8")
    entries = parse_catalog(src)
    translations = json.loads(ZH_JSON.read_text(encoding="utf-8"))

    items = []
    fns = []
    untranslated = []
    for idx, e in enumerate(entries):
        id_ = e["id"]
        en_raw = e["args"][1].strip()
        value = translations.get(id_)
        fn_name = f"zh_{idx}_{safe_ident(id_)}"
        if value is None:
            untranslated.append(id_)
            fns.append(
                f"fn {fn_name}() -> &'static str {{\n    {en_raw}\n}}\n"
            )
            items.append((id_, f"ZhText::Fn({fn_name})"))
        elif isinstance(value, str):
            items.append((id_, f"ZhText::One({rust_str(value)})"))
        elif isinstance(value, dict) and set(value) == {"mac", "other"}:
            items.append((id_, f"ZhText::Platform({rust_str(value['mac'])}, {rust_str(value['other'])})"))
        elif isinstance(value, dict) and set(value) == {"by_os"}:
            by_os = value["by_os"]
            assert set(by_os) <= {"windows", "macos", "other"} and "other" in by_os, id_
            branches = []
            if "windows" in by_os:
                branches.append(f"if cfg!(windows) {{ {rust_str(by_os['windows'])} }}")
            if "macos" in by_os:
                prefix = "else if" if branches else "if"
                branches.append(f"{prefix} cfg!(target_os = \"macos\") {{ {rust_str(by_os['macos'])} }}")
            body = " ".join(branches)
            if branches:
                body += f" else {{ {rust_str(by_os['other'])} }}"
            else:
                body = f"{{ {rust_str(by_os['other'])} }}"
            fns.append(f"fn {fn_name}() -> &'static str {{\n    {body}\n}}\n")
            items.append((id_, f"ZhText::Fn({fn_name})"))
        else:
            raise ValueError(f"unsupported translation value for {id_}: {value!r}")

    items.sort(key=lambda kv: kv[0].encode("utf-8"))
    ids = [k for k, _ in items]
    assert len(ids) == len(set(ids)), "duplicate catalog ids"

    lines = []
    lines.append("//! Simplified Chinese (`zh-CN`) desktop UI catalog overlay. Generated by")
    lines.append("//! `tools/zh/sync_desktop_i18n.py` from `tools/zh/desktop-zh.json`.")
    lines.append("//!")
    lines.append("//! The upstream `catalog!` / `link_ui_catalog!` declarations stay untouched so")
    lines.append("//! upstream syncs merge cleanly; Chinese copy lives here keyed by message id.")
    lines.append("//! Messages without an entry fall back to English in `Message::in_language`.")
    lines.append("")
    if any("platform_text!" in fn for fn in fns):
        lines.append("macro_rules! platform_text {")
        lines.append("    ($mac:literal, $other:literal) => {")
        lines.append("        if cfg!(target_os = \"macos\") {")
        lines.append("            $mac")
        lines.append("        } else {")
        lines.append("            $other")
        lines.append("        }")
        lines.append("    };")
        lines.append("}")
        lines.append("")
    lines.append("#[derive(Clone, Copy)]")
    lines.append("enum ZhText {")
    lines.append("    One(&'static str),")
    lines.append("    Platform(&'static str, &'static str),")
    lines.append("    Fn(fn() -> &'static str),")
    lines.append("}")
    lines.append("")
    lines.append("impl ZhText {")
    lines.append("    #[inline]")
    lines.append("    fn get(self) -> &'static str {")
    lines.append("        match self {")
    lines.append("            Self::One(text) => text,")
    lines.append("            Self::Platform(mac, other) => {")
    lines.append("                if cfg!(target_os = \"macos\") { mac } else { other }")
    lines.append("            }")
    lines.append("            Self::Fn(func) => func(),")
    lines.append("        }")
    lines.append("    }")
    lines.append("}")
    lines.append("")
    lines.extend(fns)
    lines.append("static ZH_MESSAGES: &[(&str, ZhText)] = &[")
    for id_, expr in items:
        lines.append(f"    ({json.dumps(id_, ensure_ascii=False)}, {expr}),")
    lines.append("];")
    lines.append("")
    lines.append("/// Chinese copy for a catalog message id, if one is available.")
    lines.append("pub(super) fn message(id: &str) -> Option<&'static str> {")
    lines.append("    ZH_MESSAGES")
    lines.append("        .binary_search_by(|(key, _)| (*key).cmp(id))")
    lines.append("        .ok()")
    lines.append("        .map(|index| ZH_MESSAGES[index].1.get())")
    lines.append("}")
    lines.append("")

    OUT_RS.write_text("\n".join(lines), encoding="utf-8", newline="\n")
    if args.report:
        Path(args.report).write_text("\n".join(untranslated) + ("\n" if untranslated else ""), encoding="utf-8")
    print(f"desktop i18n overlay: {len(items)} entries, {len(untranslated)} untranslated")
    if untranslated:
        print("untranslated ids: " + ", ".join(untranslated[:30]) + (" ..." if len(untranslated) > 30 else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
