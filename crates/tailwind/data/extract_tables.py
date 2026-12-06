#!/usr/bin/env python3
"""从钉住的 Tailwind CSS 4.3.5 源码重新提取顺序表，并与仓库里的表比对。

本脚本只读取参考克隆里的源文件文本，不执行克隆里的任何代码：

    python -I extract_tables.py --ref <tailwindcss 克隆根> --out <本目录>           # 重新生成
    python -I extract_tables.py --ref <tailwindcss 克隆根> --out <本目录> --check   # 只比对

克隆的 HEAD 必须是钉住的 commit；版本、commit 与源文件 sha256 写进每张表的
表头。`--check` 在任何字节差异时以非零状态退出，并打印第一处差异所在行。
"""

from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import sys
from pathlib import Path

PINNED_COMMIT = "30cfc528020405fb69c28d3904758c3cb0e4fd96"
VERSION = "4.3.5"
PKG = "packages/tailwindcss"

# `Variants.compare`、`getVariantOrder`、`getPropertySort` 与两个 compare 工具的
# 判定键。键名是本仓库给每条规则起的名字；行号由脚本在源码里定位锚点得到，
# 锚点必须唯一出现，否则提取失败。
# (scope, key, file, anchor)
SORT_KEYS: list[tuple[str, str, str, str]] = [
    ("compare", "identity", "src/variants.ts", "if (a === z) return 0\n    if (a === null) return -1"),
    ("compare", "null-first", "src/variants.ts", "if (a === null) return -1"),
    ("compare", "both-arbitrary-by-selector", "src/variants.ts",
     "if (a.kind === 'arbitrary' && z.kind === 'arbitrary') {"),
    ("compare", "arbitrary-last", "src/variants.ts", "} else if (a.kind === 'arbitrary') {"),
    ("compare", "root-order", "src/variants.ts", "let orderedByVariant = aOrder - zOrder"),
    ("compare", "compound-inner-compare", "src/variants.ts",
     "let order = this.compare(a.variant, z.variant)"),
    ("compare", "compound-modifier", "src/variants.ts", "if (a.modifier && z.modifier) {"),
    ("compare", "group-compare-fn", "src/variants.ts", "let compareFn = this.compareFns.get(aOrder)"),
    ("compare", "root-name", "src/variants.ts", "if (a.root !== z.root) return a.root < z.root ? -1 : 1"),
    ("compare", "functional-null-value-first", "src/variants.ts", "if (aValue === null) return -1"),
    ("compare", "functional-arbitrary-value-last", "src/variants.ts",
     "if (aValue.kind === 'arbitrary' && zValue.kind !== 'arbitrary') return 1"),
    ("compare", "functional-value", "src/variants.ts", "return aValue.value < zValue.value ? -1 : 1"),
    ("variant-rank", "sort-parsed-variants-by-compare", "src/design-system.ts",
     "variants.sort((a, z) => this.variants.compare(a, z))"),
    ("variant-rank", "skip-null", "src/design-system.ts", "if (variant === null) {"),
    ("variant-rank", "new-index-when-compare-nonzero", "src/design-system.ts",
     "if (prevVariant !== undefined && this.variants.compare(prevVariant, variant) !== 0) {"),
    ("variant-mask", "bit-per-variant-rank", "src/compile.ts",
     "variantOrder |= 1n << BigInt(variantOrderMap.get(variant)!)"),
    ("rule-sort", "variant-mask-numeric", "src/compile.ts",
     "if (aSorting.variants - zSorting.variants !== 0n) {"),
    ("rule-sort", "property-first-difference-asc", "src/compile.ts",
     "(aSorting.properties.order[offset] ?? Infinity) -"),
    ("rule-sort", "declaration-count-desc", "src/compile.ts",
     "zSorting.properties.count - aSorting.properties.count ||"),
    ("rule-sort", "candidate-natural-compare", "src/compile.ts",
     "compare(aSorting.candidate, zSorting.candidate)"),
    ("property-sort", "count-declarations", "src/compile.ts", "count++"),
    ("property-sort", "tw-sort-single-index", "src/compile.ts", "if (node.property === '--tw-sort') {"),
    ("property-sort", "declared-property-index", "src/compile.ts",
     "let idx = GLOBAL_PROPERTY_ORDER.indexOf(node.property)"),
    ("property-sort", "indices-sorted-asc", "src/compile.ts",
     "order: Array.from(order).sort((a, z) => a - z),"),
    ("natural-compare", "digit-run-as-number", "src/utils/compare.ts",
     "if (aCode >= ZERO && aCode <= NINE && zCode >= ZERO && zCode <= NINE) {"),
    ("natural-compare", "equal-number-lexical-fallback", "src/utils/compare.ts",
     "if (aNumber < zNumber) return -1"),
    ("natural-compare", "char-code-difference", "src/utils/compare.ts", "return aCode - zCode"),
    ("natural-compare", "shorter-first", "src/utils/compare.ts", "return a.length - z.length"),
    ("breakpoint-compare", "identity", "src/utils/compare-breakpoints.ts", "if (a === z) return 0"),
    ("breakpoint-compare", "function-name-bucket", "src/utils/compare-breakpoints.ts",
     "a.slice(0, aIsCssFunction)"),
    ("breakpoint-compare", "unit-bucket", "src/utils/compare-breakpoints.ts", "a.replace(/[\\d.]+/g, '')"),
    ("breakpoint-compare", "bucket-name-asc", "src/utils/compare-breakpoints.ts",
     "(aBucket === zBucket ? 0 : aBucket < zBucket ? -1 : 1) ||"),
    ("breakpoint-compare", "value-asc-or-desc", "src/utils/compare-breakpoints.ts",
     "(direction === 'asc' ? parseFloat(a) - parseFloat(z) : parseFloat(z) - parseFloat(a))"),
    ("breakpoint-compare", "nan-lexical-fallback", "src/utils/compare-breakpoints.ts",
     "if (Number.isNaN(order)) {"),
]

# preflight 里被 ZenUI 采用为 base 原点的声明。依据是 ADR 0075 的 base 原点条款：
# 每个元素种类 display: block；box-sizing: border-box; margin: 0; padding: 0;
# border: 0 solid；根 line-height: 1.5、tab-size: 4；链接继承颜色与装饰线；
# img、svg、video、canvas 是 block 且 max-width: 100%；按钮与输入继承字体、
# 颜色透明、圆角 0；列表去掉标记；表格折叠边框。
PREF_LIGHT_ADOPTED: set[tuple[str, str]] = {
    ("*, ::after, ::before, ::backdrop, ::file-selector-button", "box-sizing"),
    ("*, ::after, ::before, ::backdrop, ::file-selector-button", "margin"),
    ("*, ::after, ::before, ::backdrop, ::file-selector-button", "padding"),
    ("*, ::after, ::before, ::backdrop, ::file-selector-button", "border"),
    ("html, :host", "line-height"),
    ("html, :host", "tab-size"),
    ("a", "color"),
    ("a", "text-decoration"),
    ("table", "border-collapse"),
    ("ol, ul, menu", "list-style"),
    ("img, svg, video, canvas, audio, iframe, embed, object", "display"),
    ("img, video", "max-width"),
    ("button, input, select, optgroup, textarea, ::file-selector-button", "font"),
    ("button, input, select, optgroup, textarea, ::file-selector-button", "color"),
    ("button, input, select, optgroup, textarea, ::file-selector-button", "border-radius"),
    ("button, input, select, optgroup, textarea, ::file-selector-button", "background-color"),
}


class ExtractError(Exception):
    """源码不符合提取器的前提；消息直接展示给使用者。"""


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def blank_comments(text: str) -> str:
    """把 // 与 /* */ 注释替换成空格，保留字符串字面量与换行。"""
    out: list[str] = []
    index = 0
    length = len(text)
    while index < length:
        char = text[index]
        if char in "'\"`":
            quote = char
            out.append(char)
            index += 1
            while index < length:
                out.append(text[index])
                if text[index] == "\\" and index + 1 < length:
                    out.append(text[index + 1])
                    index += 2
                    continue
                if text[index] == quote:
                    index += 1
                    break
                index += 1
            continue
        if char == "/" and index + 1 < length and text[index + 1] == "/":
            while index < length and text[index] != "\n":
                out.append(" ")
                index += 1
            continue
        if char == "/" and index + 1 < length and text[index + 1] == "*":
            out.append("  ")
            index += 2
            while index < length and not (text[index] == "*" and index + 1 < length and text[index + 1] == "/"):
                out.append("\n" if text[index] == "\n" else " ")
                index += 1
            out.append("  ")
            index += 2
            continue
        out.append(char)
        index += 1
    return "".join(out)


def blank_strings(text: str) -> str:
    """把字符串字面量的内容替换成空格；引号保留，结构字符不再受内容影响。"""
    out: list[str] = []
    index = 0
    length = len(text)
    while index < length:
        char = text[index]
        if char in "'\"`":
            quote = char
            out.append(char)
            index += 1
            while index < length:
                if text[index] == "\\" and index + 1 < length:
                    out.append("  ")
                    index += 2
                    continue
                if text[index] == quote:
                    out.append(char)
                    index += 1
                    break
                out.append("\n" if text[index] == "\n" else " ")
                index += 1
            continue
        out.append(char)
        index += 1
    return "".join(out)


def line_of(text: str, position: int) -> int:
    return text.count("\n", 0, position) + 1


def match_bracket(code: str, open_index: int, opener: str, closer: str) -> int:
    depth = 0
    for index in range(open_index, len(code)):
        char = code[index]
        if char == opener:
            depth += 1
        elif char == closer:
            depth -= 1
            if depth == 0:
                return index
    raise ExtractError(f"未闭合的 {opener}（位置 {open_index}）")


def normalize(value: str) -> str:
    return " ".join(value.split())


def header(table: str, source: str, sha256: str, columns: list[str], notes: list[str] | None = None) -> list[str]:
    lines = [
        f"# table: {table}",
        f"# source: {source}",
        f"# commit: {PINNED_COMMIT}",
        f"# version: {VERSION}",
        f"# sha256: {sha256}",
    ]
    for note in notes or []:
        lines.append(f"# note: {note}")
    lines.append("# columns: " + "\t".join(columns))
    return lines


def render(headers: list[str], rows: list[list[str]]) -> str:
    return "\n".join(headers + ["\t".join(cell(value) for value in row) for row in rows]) + "\n"


def cell(value: str) -> str:
    """把单元格压成一行：换行写成 `\n`，制表符与回车不允许出现。"""
    if "\t" in value or "\r" in value:
        raise ExtractError(f"单元格里有制表符或回车：{value!r}")
    if "\\n" in value:
        raise ExtractError(f"单元格里已有字面量 `\\n`，转义后无法还原：{value!r}")
    return value.replace("\n", "\\n")


def extract_property_order(text: str) -> list[list[str]]:
    rows: list[list[str]] = []
    for number, line in enumerate(text.splitlines(), 1):
        match = re.match(r"^\s*'([A-Za-z0-9_-]+)',\s*$", line)
        if match:
            rows.append([str(len(rows)), match.group(1), str(number)])
    if not rows:
        raise ExtractError("property-order.ts 里没有找到属性条目")
    return rows


def extract_variant_order(text: str) -> list[list[str]]:
    clean = blank_comments(text)
    code = blank_strings(clean)

    first = re.search(r"(?m)^  staticVariant\('", clean)
    if first is None:
        raise ExtractError("variants.ts 里没有找到第一个顶层注册")

    registration = re.compile(
        r"(?m)^[ \t]*(?:variants\.(?P<kind>static|functional|compound)|staticVariant)\("
    )
    group_call = re.compile(r"(?m)^[ \t]*variants\.group\(")

    events: list[tuple[int, str, re.Match[str]]] = []
    for match in registration.finditer(clean, first.start()):
        events.append((match.start(), "registration", match))
    for match in group_call.finditer(clean, first.start()):
        events.append((match.start(), "group", match))
    events.sort(key=lambda event: event[0])

    last_order = 0
    group: dict[str, object] | None = None
    rows: list[list[str]] = []

    def register(match: re.Match[str], inside: dict[str, object] | None) -> None:
        nonlocal last_order
        open_index = clean.index("(", match.start())
        # 只解析调用的第一个参数：apply 函数里的正则字面量会让括号配对失真。
        head = re.match(
            r"\s*(?:'([^']*)'|([A-Za-z_$][A-Za-z0-9_$]*))\s*(,|\))",
            clean[open_index + 1 :],
        )
        if head is None:
            raise ExtractError(f"第 {line_of(clean, match.start())} 行无法解析注册名")
        kind = match.group("kind") or "static"
        theme = "-"
        if head.group(1) is not None:
            name = head.group(1)
        else:
            before = clean[: match.start()]
            namespace = re.findall(r"theme\.namespace\('(--[a-z-]+)'\)", before)
            if not namespace:
                raise ExtractError(f"第 {line_of(clean, match.start())} 行的注册名来自主题但找不到命名空间")
            theme = namespace[-1]
            name = f"@theme({theme})"
        if inside is not None:
            order = int(inside["order"])
        else:
            order = last_order + 1
        last_order = order
        rows.append(
            [
                str(order),
                kind,
                name,
                str(line_of(clean, match.start())),
                str(inside["label"]) if inside is not None else "-",
                theme if inside is None else str(inside["theme"]),
            ]
        )

    for position, kind, match in events:
        if kind == "group":
            open_index = clean.index("(", position)
            body_open = code.index("{", open_index)
            body_close = match_bracket(code, body_open, "{", "}")
            tail_close = body_close + 1
            depth = 0
            while code[tail_close] != ")" or depth != 0:
                if code[tail_close] == "(":
                    depth += 1
                elif code[tail_close] == ")":
                    depth -= 1
                tail_close += 1
            tail = clean[body_close + 1 : tail_close]
            direction = re.search(r"'(asc|desc)'", tail)
            lookup = re.search(r"\b(resolvedBreakpoints|resolvedWidths)\b", tail)
            if direction is None or lookup is None:
                raise ExtractError(f"第 {line_of(clean, position)} 行的 group 没有可识别的比较函数")
            theme = "--breakpoint" if lookup.group(1) == "resolvedBreakpoints" else "--container"
            order = last_order + 1
            members = [
                event for event in events
                if event[1] == "registration" and body_open < event[0] < body_close
            ]
            if not members:
                raise ExtractError(f"第 {line_of(clean, position)} 行的 group 里没有注册")
            label = "-"
            for _, _, member in members:
                member_open = clean.index("(", member.start())
                member_head = re.match(
                    r"\s*'([^']*)'",
                    clean[member_open + 1 :],
                )
                if member_head is not None:
                    label = member_head.group(1)
                    break
            group = {
                "order": order,
                "label": label,
                "theme": theme,
                "direction": direction.group(1),
                "end": body_close,
            }
            continue
        if group is not None and position > int(group["end"]):
            last_order = int(group["order"])
            group = None
        register(match, group)
    return rows


def extract_sort_keys(sources: dict[str, str]) -> list[list[str]]:
    rows: list[list[str]] = []
    steps: dict[str, int] = {}
    for scope, key, file, anchor in SORT_KEYS:
        text = sources[file]
        occurrences = [index for index in range(len(text)) if text.startswith(anchor, index)]
        if len(occurrences) != 1:
            raise ExtractError(f"{file} 里锚点 {anchor!r} 出现 {len(occurrences)} 次，应恰好一次")
        steps[scope] = steps.get(scope, 0) + 1
        rows.append([str(steps[scope]), scope, key, file, str(line_of(text, occurrences[0])), anchor])
    return rows


def extract_natural_compare_vectors(text: str) -> list[list[str]]:
    clean = blank_comments(text)
    rows: list[list[str]] = []
    pair = re.compile(r"(?m)^\s*\['([^']*)', '([^']*)', (LESS|EQUAL|GREATER)\],\s*$")
    sign = {"LESS": "-1", "EQUAL": "0", "GREATER": "1"}
    for match in pair.finditer(clean):
        rows.append(["pair", match.group(1), match.group(2), sign[match.group(3)], str(line_of(clean, match.start()))])
    for match in re.finditer(r"\.sort\(compare\)", clean):
        tail = clean[match.end() : match.end() + 200]
        if re.match(r"\s*,?\s*\)\.toMatchInlineSnapshot\(`", tail):
            # `expect([...].sort(() => Math.random() - 0.5).sort(compare)).toMatchInlineSnapshot(...)`
            expect_at = clean.rindex("expect(", 0, match.start())
            start = clean.index("[", expect_at)
            inputs = re.findall(r"'([^']*)'", clean[start : match.start()])
            snapshot_open = clean.index("`", match.end())
            snapshot_close = clean.index("`", snapshot_open + 1)
            expected = re.findall(r'"([^"]*)"', clean[snapshot_open:snapshot_close])
            line = line_of(clean, start)
        elif re.match(r"\s*expect\(sorted\)\.toEqual\(\[", tail):
            # `let classes = [...]; ... [...permutation].sort(compare); expect(sorted).toEqual([...])`
            equal_at = clean.index("toEqual([", match.end())
            expected = re.findall(r"'([^']*)'", clean[equal_at : clean.index("]", equal_at)])
            assign_at = clean.rindex("let classes = [", 0, match.start())
            inputs = re.findall(r"'([^']*)'", clean[assign_at : clean.index("]", assign_at)])
            line = line_of(clean, assign_at)
        else:
            raise ExtractError(
                f"compare.test.ts 第 {line_of(clean, match.start())} 行的排序用例形状无法识别"
            )
        if not inputs or sorted(inputs) != sorted(expected):
            raise ExtractError(f"compare.test.ts 第 {line} 行的排序用例不是输入的排列")
        rows.append(["sort", ",".join(inputs), ",".join(expected), "", str(line)])
    if not rows:
        raise ExtractError("compare.test.ts 里没有提取到用例")
    return rows


def extract_class_order_vectors(text: str) -> list[list[str]]:
    clean = blank_comments(text)
    start = clean.index("const table = [")
    end = clean.index("] as const", start)
    row = re.compile(r"(?m)^\s*\['([^']+)', '([^']+)'\],\s*$")
    rows = [
        [match.group(1), match.group(2), str(line_of(clean, match.start()))]
        for match in row.finditer(clean, start, end)
    ]
    if not rows:
        raise ExtractError("sort.test.ts 里没有提取到 class 顺序用例")
    return rows


def extract_theme(text: str) -> list[list[str]]:
    clean = blank_comments(text)
    lines = clean.split("\n")
    rows: list[list[str]] = []
    block: str | None = None
    depth = 0
    skip_until = -1
    index = 0
    while index < len(lines):
        line = lines[index]
        stripped = line.strip()
        if block is None:
            match = re.match(r"^@theme\s+(.*?)\s*\{\s*$", stripped)
            if match:
                block = match.group(1)
                depth = 1
            index += 1
            continue
        if index <= skip_until:
            index += 1
            continue
        if stripped.startswith("@"):
            opened = line.count("{")
            closed = line.count("}")
            depth += opened - closed
            skip_until = index
            while depth > 1 and index < len(lines) - 1:
                index += 1
                depth += lines[index].count("{") - lines[index].count("}")
            if depth == 1:
                skip_until = -1
            index += 1
            continue
        match = re.match(r"^\s*(--[A-Za-z0-9_-]+):\s*(.*)$", line)
        if match:
            name = match.group(1)
            value_parts = [match.group(2)]
            start = index
            while not value_parts[-1].rstrip().endswith(";"):
                index += 1
                if index >= len(lines):
                    raise ExtractError(f"theme.css 第 {start + 1} 行的声明没有结束")
                value_parts.append(lines[index])
            value = normalize(" ".join(value_parts).rstrip().rstrip(";"))
            rows.append([block, name, value, str(start + 1)])
        if "}" in line and stripped == "}":
            block = None
            depth = 0
        index += 1
    if not rows:
        raise ExtractError("theme.css 里没有提取到自定义属性")
    return rows


def extract_preflight(text: str) -> list[list[str]]:
    clean = blank_comments(text)
    lines = clean.split("\n")
    rows: list[list[str]] = []
    # 栈元素：("rules", at-rule 前缀) 或 ("decls", 选择器)。
    stack: list[tuple[str, str]] = [("rules", "")]
    prelude: list[str] = []
    pending: tuple[str, list[str], int] | None = None
    for number, line in enumerate(lines, 1):
        stripped = line.strip()
        if not stripped:
            continue
        kind, context = stack[-1]
        if kind == "decls":
            if pending is not None:
                name, parts, start = pending
                parts.append(stripped)
                if stripped.endswith(";"):
                    rows.append([context, name, normalize(" ".join(parts).rstrip().rstrip(";")), str(start)])
                    pending = None
                continue
            if stripped == "}":
                stack.pop()
                continue
            match = re.match(r"^([-A-Za-z]+):\s*(.*)$", stripped)
            if match is None:
                raise ExtractError(f"preflight.css 第 {number} 行不是声明：{stripped!r}")
            name = match.group(1)
            if match.group(2).endswith(";"):
                rows.append([context, name, normalize(match.group(2).rstrip(";")), str(number)])
            else:
                pending = (name, [match.group(2)], number)
            continue
        if stripped == "}":
            if len(stack) == 1:
                raise ExtractError(f"preflight.css 第 {number} 行有多余的 }}")
            stack.pop()
            prelude = []
            continue
        if stripped.endswith("{"):
            head = stripped[:-1].strip()
            combined = normalize(" ".join(prelude + [head]))
            prelude = []
            if combined.startswith("@"):
                stack.append(("rules", combined))
            else:
                selector = f"{context} {combined}".strip() if context else combined
                stack.append(("decls", selector))
            continue
        prelude.append(stripped)
    if len(stack) != 1 or pending is not None:
        raise ExtractError("preflight.css 的块没有闭合")
    found = {(row[0], row[1]) for row in rows}
    missing = PREF_LIGHT_ADOPTED - found
    if missing:
        raise ExtractError(f"preflight.css 里找不到已登记采用的声明：{sorted(missing)}")
    for row in rows:
        row.append("1" if (row[0], row[1]) in PREF_LIGHT_ADOPTED else "0")
    return rows


def build_tables(ref: Path) -> dict[str, str]:
    def read(relative: str) -> tuple[str, str]:
        path = ref / PKG / relative
        if not path.is_file():
            raise ExtractError(f"缺少源文件 {path}")
        return path.read_text(encoding="utf-8"), sha256_file(path)

    sources: dict[str, str] = {}
    digests: dict[str, str] = {}
    for relative in [
        "src/property-order.ts",
        "src/variants.ts",
        "src/design-system.ts",
        "src/compile.ts",
        "src/utils/compare.ts",
        "src/utils/compare-breakpoints.ts",
        "src/utils/compare.test.ts",
        "src/sort.test.ts",
        "theme.css",
        "preflight.css",
    ]:
        sources[relative], digests[relative] = read(relative)

    tables: dict[str, str] = {}
    tables["property-order.tsv"] = render(
        header("property-order", f"{PKG}/src/property-order.ts", digests["src/property-order.ts"],
               ["index", "property", "line"]),
        extract_property_order(sources["src/property-order.ts"]),
    )
    tables["variant-order.tsv"] = render(
        header("variant-order", f"{PKG}/src/variants.ts", digests["src/variants.ts"],
               ["order", "kind", "name", "line", "group", "theme"],
               ["order 与 Variants.set/group/nextOrder 的注册顺序一致；group 列是断点与容器组的首个功能变体名；",
                "theme 列是组内比较函数读取的主题命名空间；@theme(--breakpoint) 表示名字来自主题键。"]),
        extract_variant_order(sources["src/variants.ts"]),
    )
    sort_key_tables = {
        "variant-compare.tsv": ("src/variants.ts", ("compare", "variant-rank")),
        "rule-sort.tsv": ("src/compile.ts", ("variant-mask", "rule-sort", "property-sort")),
        "natural-compare.tsv": ("src/utils/compare.ts", ("natural-compare",)),
        "breakpoint-compare.tsv": ("src/utils/compare-breakpoints.ts", ("breakpoint-compare",)),
    }
    sort_rows = extract_sort_keys(sources)
    for name, (relative, scopes) in sort_key_tables.items():
        rows = [row for row in sort_rows if row[1] in scopes]
        tables[name] = render(
            header(name[:-4], f"{PKG}/{relative}", digests[relative],
                   ["step", "scope", "key", "file", "line", "anchor"],
                   ["step 在每个 scope 内从 1 递增，表示该 scope 的判定顺序；anchor 是源码里唯一出现的片段，换行写成 `\\n`。"]),
            rows,
        )
    tables["natural-compare-vectors.tsv"] = render(
        header("natural-compare-vectors", f"{PKG}/src/utils/compare.test.ts",
               digests["src/utils/compare.test.ts"], ["kind", "a", "b", "expected", "line"],
               ["pair：expected 是 Math.sign(compare(a, b))；sort：a 是输入、b 是排序后的结果，逗号分隔。"]),
        extract_natural_compare_vectors(sources["src/utils/compare.test.ts"]),
    )
    tables["class-order-vectors.tsv"] = render(
        header("class-order-vectors", f"{PKG}/src/sort.test.ts", digests["src/sort.test.ts"],
               ["input", "expected", "line"],
               ["getClassOrder 的期望顺序；设计系统用 sort.test.ts 第 6–14 行的自定义主题，只声明",
                "--spacing-1/3/4 与 --color-red-500/--color-blue-500。"]),
        extract_class_order_vectors(sources["src/sort.test.ts"]),
    )
    tables["theme.tsv"] = render(
        header("theme", f"{PKG}/theme.css", digests["theme.css"], ["block", "name", "value", "line"],
               ["block 是 @theme 的参数；@keyframes 块不是主题变量，不在表内。"]),
        extract_theme(sources["theme.css"]),
    )
    tables["preflight.tsv"] = render(
        header("preflight", f"{PKG}/preflight.css", digests["preflight.css"],
               ["selector", "property", "value", "line", "adopted"],
               ["adopted 为 1 的声明是 ADR 0075 的 base 原点子集；其余保留以便核对未采用的部分。"]),
        extract_preflight(sources["preflight.css"]),
    )
    return tables


def first_difference(expected: str, actual: str) -> str:
    expected_lines = expected.split("\n")
    actual_lines = actual.split("\n")
    for number in range(max(len(expected_lines), len(actual_lines))):
        left = expected_lines[number] if number < len(expected_lines) else "<文件结尾>"
        right = actual_lines[number] if number < len(actual_lines) else "<文件结尾>"
        if left != right:
            return f"第 {number + 1} 行\n  期望：{left}\n  实际：{right}"
    return "内容相同"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--ref", required=True, type=Path, help="tailwindcss 克隆根目录")
    parser.add_argument("--out", required=True, type=Path, help="表所在目录")
    parser.add_argument("--check", action="store_true", help="只比对，不写文件")
    args = parser.parse_args()

    try:
        head = subprocess.run(
            ["git", "-C", str(args.ref), "rev-parse", "HEAD"],
            check=True, capture_output=True, text=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"无法读取克隆的 HEAD：{error}", file=sys.stderr)
        return 2
    if head != PINNED_COMMIT:
        print(f"克隆 HEAD 是 {head}，应为钉住的 {PINNED_COMMIT}", file=sys.stderr)
        return 2

    try:
        tables = build_tables(args.ref)
    except ExtractError as error:
        print(f"提取失败：{error}", file=sys.stderr)
        return 2

    if args.check:
        differences = []
        for name, content in tables.items():
            path = args.out / name
            if not path.is_file():
                differences.append(f"{name}: 缺少文件")
                continue
            actual = path.read_text(encoding="utf-8", newline="")
            if actual != content:
                differences.append(f"{name}: {first_difference(content, actual)}")
        if differences:
            print("顺序表与钉住的源码不一致：", file=sys.stderr)
            for difference in differences:
                print(difference, file=sys.stderr)
            return 1
        print(f"顺序表与钉住的源码一致（{len(tables)} 张表，commit {PINNED_COMMIT[:7]}）")
        return 0

    args.out.mkdir(parents=True, exist_ok=True)
    for name, content in tables.items():
        (args.out / name).write_text(content, encoding="utf-8", newline="\n")
    print(f"已写入 {len(tables)} 张表到 {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
