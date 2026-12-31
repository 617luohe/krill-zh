#!/usr/bin/env python3
"""Regenerate the zh-CN tail overlay of the mobile PWA i18n.js asset.

The upstream `const ko = { ... }` catalog stays untouched. Chinese values live in
tools/zh/mobile-zh.json keyed by the English catalog text; this script writes an
aligned value table (plus key fingerprint) at the end of i18n.js and rebuilds
i18n.js.gz. Missing keys fall back to English at runtime and are reported.
"""
from __future__ import annotations

import argparse
import gzip
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
I18N_JS = ROOT / "crates/krilld/src/mobile/assets/i18n.js"
ZH_JSON = Path(__file__).with_name("mobile-zh.json")
MARKER = "// Simplified Chinese (zh-CN) overlay."
TRACKED_KEY_OLD = '"Translate English thinking into Korean": "한국어 설정 시 영문 생각 과정을 실시간으로 한국어 번역합니다.",'
TRACKED_KEY_NEW = '"Translate English thinking into the selected language": "선택한 언어로 영문 생각 과정을 실시간 번역합니다.",'


def read_js_string(s: str, i: int):
    quote = s[i]
    assert quote in "\"'"
    j = i + 1
    out = []
    while j < len(s):
        c = s[j]
        if c == quote:
            return "".join(out), j + 1
        if c == "\\":
            e = s[j + 1]
            mp = {"n": "\n", "r": "\r", "t": "\t", "\\": "\\", '"': '"', "'": "'", "0": "\0"}
            if e in mp:
                out.append(mp[e]); j += 2
            elif e == "u":
                if s[j + 2] == "{":
                    k = s.index("}", j + 2)
                    out.append(chr(int(s[j + 3:k], 16))); j = k + 1
                else:
                    out.append(chr(int(s[j + 2:j + 6], 16))); j += 6
            else:
                out.append(e); j += 2
        else:
            out.append(c); j += 1
    raise ValueError("unterminated string in i18n.js")


def ko_keys(src: str):
    start = src.index("const ko = {\n") + len("const ko = {\n")
    end = src.index("\n};\n", start)
    body = src[start:end]
    keys = []
    i = 0
    n = len(body)
    while True:
        while i < n and body[i].isspace():
            i += 1
        if i >= n:
            break
        if body[i] in "\"'":
            key, i = read_js_string(body, i)
        else:
            m = re.match(r"[A-Za-z_$][A-Za-z0-9_$]*", body[i:])
            assert m, repr(body[i:i + 60])
            key = m.group(0); i += len(key)
        while i < n and body[i].isspace():
            i += 1
        assert body[i] == ":", repr(body[i:i + 30]); i += 1
        while i < n and body[i].isspace():
            i += 1
        if body[i] in "\"'":
            _, i = read_js_string(body, i)
        else:
            depth = 0
            while i < n:
                c = body[i]
                if c in "([{":
                    depth += 1
                elif c in ")]}":
                    depth -= 1
                elif c == "," and depth == 0:
                    break
                i += 1
        while i < n and body[i].isspace():
            i += 1
        if i < n and body[i] == ",":
            i += 1
        keys.append(key)
    return keys


def fingerprint(keys):
    h = 2166136261
    for key in keys:
        data = key.encode("utf-16-le")
        for i in range(0, len(data), 2):
            h ^= data[i] | (data[i + 1] << 8)
            h = (h * 16777619) & 0xFFFFFFFF
    return f"{h:08x}"


WRAPPER = r'''
// Simplified Chinese (zh-CN) overlay. Kept as a tail patch so upstream catalog
// edits merge without conflicts; untranslated keys fall back to English.
(() => {
const M = (globalThis.KrillMobile ||= {});
const base = M.i18n;
if (!base) return;
// Values align with the ko key order of the base catalog. The key fingerprint
// guards against silent misalignment after an upstream catalog change.
const ZH_VALUES = __VALUES__;
const ZH_KEY_COUNT = __COUNT__;
const ZH_KEY_FINGERPRINT = "__FINGERPRINT__";
const languageDesc = Object.getOwnPropertyDescriptor(base, "language");
const dictionaryDesc = Object.getOwnPropertyDescriptor(base, "dictionary");
const originalT = base.t;
const originalConfigure = base.configure;
const originalFormatDate = base.formatDate;
const originalFormatTime = base.formatTime;
const originalFormatNumber = base.formatNumber;
const originalDictionary = dictionaryDesc.get ? dictionaryDesc.get.call(base) : dictionaryDesc.value;
const keys = Object.keys(originalDictionary);
let hash = 2166136261;
for (const key of keys) {
  for (let i = 0; i < key.length; i++) {
    hash ^= key.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
}
const aligned = keys.length === ZH_KEY_COUNT && (hash >>> 0).toString(16).padStart(8, "0") === ZH_KEY_FINGERPRINT;
const zh = {};
for (let i = 0; i < keys.length; i++) {
  const key = keys[i];
  zh[key] = aligned && typeof ZH_VALUES[i] === "string" && ZH_VALUES[i] ? ZH_VALUES[i] : key;
}
let zhActive = false;
function detectLanguage() {
  const nav = globalThis.navigator;
  const list = [
    ...(Array.isArray(nav?.languages) ? nav.languages : []),
    nav?.language || "",
  ];
  for (const raw of list) {
    const tag = String(raw || "").trim();
    if (!tag) continue;
    if (/^ko(?:[-_]|$)/i.test(tag)) return "ko";
    if (/^zh(?:[-_](?:cn|hans)(?:[-_]|$)|$)/i.test(tag)) return "zh-CN";
    if (/^en(?:[-_]|$)/i.test(tag)) return "en";
  }
  return "en";
}
function configure(value) {
  const raw = String(value ?? "").trim();
  const explicit =
    value === "ko" || value === "en"
      ? value
      : /^zh(?:[-_](?:cn|hans)(?:[-_]|$)|$)/i.test(raw)
        ? "zh-CN"
        : null;
  const language = explicit || detectLanguage();
  zhActive = language === "zh-CN";
  if (zhActive) {
    originalConfigure("en");
    if (globalThis.document?.documentElement) document.documentElement.lang = "zh-CN";
    return "zh-CN";
  }
  return originalConfigure(language);
}
function lookupZh(text) {
  if (typeof text !== "string") return null;
  if (Object.hasOwn(zh, text)) return zh[text];
  if (text.includes("\u2019")) {
    const ascii = text.replaceAll("\u2019", "'");
    if (Object.hasOwn(zh, ascii)) return zh[ascii];
  }
  return null;
}
function t(text, ...values) {
  if (!zhActive) return originalT(text, ...values);
  let out = lookupZh(text);
  if (out == null) return originalT(text, ...values);
  values.forEach((v, i) => {
    out = out.replaceAll(`{${i}}`, String(v));
  });
  return out;
}
function formatDate(ms, opts) {
  if (!zhActive) return originalFormatDate(ms, opts);
  const d = ms instanceof Date ? ms : new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  try {
    return d.toLocaleString("zh-CN", opts);
  } catch {
    return d.toLocaleString(undefined, opts);
  }
}
function formatTime(ms, opts) {
  if (!zhActive) return originalFormatTime(ms, opts);
  const d = ms instanceof Date ? ms : new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  try {
    return d.toLocaleTimeString("zh-CN", opts);
  } catch {
    return d.toLocaleTimeString(undefined, opts);
  }
}
function formatNumber(n, opts) {
  if (!zhActive) return originalFormatNumber(n, opts);
  const num = Number(n);
  if (!Number.isFinite(num)) return String(n ?? "");
  try {
    return num.toLocaleString("zh-CN", opts);
  } catch {
    return num.toLocaleString(undefined, opts);
  }
}
Object.defineProperties(base, {
  t: { value: t, writable: true, configurable: true, enumerable: true },
  configure: { value: configure, writable: true, configurable: true, enumerable: true },
  formatDate: { value: formatDate, writable: true, configurable: true, enumerable: true },
  formatTime: { value: formatTime, writable: true, configurable: true, enumerable: true },
  formatNumber: { value: formatNumber, writable: true, configurable: true, enumerable: true },
  language: {
    get() {
      return zhActive ? "zh-CN" : languageDesc.get.call(base);
    },
    configurable: true,
    enumerable: true,
  },
  dictionary: {
    get() {
      return zhActive ? zh : dictionaryDesc.get ? dictionaryDesc.get.call(base) : dictionaryDesc.value;
    },
    configurable: true,
    enumerable: true,
  },
});
configure();
})();
'''


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--report", help="write untranslated catalog keys (one per line)")
    args = ap.parse_args()

    src = I18N_JS.read_text(encoding="utf-8")
    marker_at = src.find("\n" + MARKER)
    base = src[:marker_at].rstrip("\n") + "\n" if marker_at >= 0 else src.rstrip("\n") + "\n"
    if TRACKED_KEY_OLD in base:
        base = base.replace(TRACKED_KEY_OLD, TRACKED_KEY_NEW, 1)
    if TRACKED_KEY_NEW not in base:
        print("warning: thinking-translation label key not found; upstream may have changed it", file=sys.stderr)
    translations = json.loads(ZH_JSON.read_text(encoding="utf-8"))
    keys = ko_keys(base)
    assert len(keys) == len(set(keys)), "duplicate ko keys"
    untranslated = [k for k in keys if k not in translations]
    values = [translations.get(k, k) for k in keys]
    fp = fingerprint(keys)
    wrapper = (
        WRAPPER.replace("__VALUES__", json.dumps(values, ensure_ascii=False))
        .replace("__COUNT__", str(len(keys)))
        .replace("__FINGERPRINT__", fp)
    )
    out = base + wrapper
    I18N_JS.write_text(out, encoding="utf-8", newline="\n")
    gz = gzip.compress(out.encode("utf-8"), compresslevel=9, mtime=0)
    Path(str(I18N_JS) + ".gz").write_bytes(gz)
    if args.report:
        Path(args.report).write_text("\n".join(untranslated) + ("\n" if untranslated else ""), encoding="utf-8")
    print(f"mobile i18n overlay: {len(keys)} keys, {len(untranslated)} untranslated, gz {len(gz)} bytes")
    if untranslated:
        print("untranslated keys: " + ", ".join(untranslated[:30]) + (" ..." if len(untranslated) > 30 else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
