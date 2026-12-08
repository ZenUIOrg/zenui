#!/usr/bin/env python3
"""从钉住的 Tailwind CSS 4.3.5 源码重新提取顺序表，并与仓库里的表比对。

本脚本只读取参考克隆里的源文件文本，不执行克隆里的任何代码：

    python -I extract_tables.py --ref <tailwindcss 克隆根> --out <本目录>           # 重新生成
    python -I extract_tables.py --ref <tailwindcss 克隆根> --out <本目录> --check   # 只比对

源文件通过 `git show <commit>:<path>` 读取钉住 commit 的 blob，工作区的改动不影响
结果；版本、commit 与源文件 sha256 写进每张表的表头。`--check` 在任何字节差异时
以非零状态退出，并打印第一处差异所在行。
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

# ── 判定表 ──────────────────────────────────────────────────────────────
# 每个 scope 是一个完整的判定过程：行按 (step, arm) 升序求值，从第一行开始。
#
#   kind    return  函数返回 result
#           next    不改状态，继续到 exit
#           set     执行 result（赋值或调用），继续到 exit
#           continue 执行 result（没有则 `-`），回到最近的前面 loop 行
#           loop    循环头：guard 是循环条件（for…of 没有条件，记整个循环头），
#                   result 是循环体或推进表达式；guard 成立就进入下一步（循环体），
#                   循环体结束后回到本行；不成立就继续到 exit
#           value   `||` 链的一个操作数，链值被赋值：result 为真时链结束，继续到 exit；
#                   为假时继续到下一步（链的下一个操作数）
#           yield   同 value，但链值是函数的返回值
#   guard   源码里的条件原文；`-` 表示恒成立（此时 arm 为 0，且这一步只有这一行）；
#           `else` 表示同一步里前面的行都没有命中
#   result  源码里的表达式原文，多条语句用 `\n` 分隔；`-` 表示没有
#   exit    这一行不返回时继续的 step；每一步最后一行的 exit 同时是「这一步没有任何
#           行命中」时继续的 step；`back` 回到最近的前面 loop 行；`-` 表示函数结束
#   anchor  这一行对应的源码片段，必须在钉住的源码里唯一出现；匹配时空白按连续空白处理
#
# 条件里的 && / || 与结果里的 ?? 属于表达式本身，按原文保留；三元表达式拆成两行。
# 提取器核对每一行的 anchor、guard 与 result，并核对 scope 的区域内每一行含控制流
# 关键字（if / else / return / continue / while / for / ? / || / &&）的源码行都被
# 某一行覆盖，所以表不可能漏掉分支。

KINDS = ("return", "next", "set", "continue", "loop", "value", "yield")
KEYWORDS = re.compile(r"(?<![\w$])(?:if|else|return|continue|while|for)(?![\w$])|[?]|\|\||&&")


class DecisionRow:
    __slots__ = ("scope", "step", "arm", "key", "kind", "guard", "result", "exit", "anchor")

    def __init__(self, scope, step, arm, key, kind, guard, result, exit, anchor):
        self.scope = scope
        self.step = step
        self.arm = arm
        self.key = key
        self.kind = kind
        self.guard = guard
        self.result = result
        self.exit = exit
        self.anchor = anchor


class Scope:
    def __init__(self, name, file, region):
        self.name = name
        self.file = file
        self.region = region
        self.rows: list[DecisionRow] = []
        self._step = 0
        self._arm = 0

    def step(self, key, kind, guard, result, exit, anchor):
        self._step += 1
        self._arm = 0 if guard == "-" else 1
        self.rows.append(DecisionRow(self.name, self._step, self._arm, key, kind, guard, result, str(exit), anchor))
        return self

    def arm(self, key, kind, guard, result, exit, anchor):
        if self._arm == 0:
            raise ExtractError(f"{self.name}: 无条件行 {self.rows[-1].key} 之后不能再加 arm")
        self._arm += 1
        self.rows.append(DecisionRow(self.name, self._step, self._arm, key, kind, guard, result, str(exit), anchor))
        return self


def scope_compare() -> Scope:
    head = "compare(a: Variant | null, z: Variant | null): number {"
    s = Scope("compare", "src/variants.ts", (head, None))
    s.step("identity", "return", "a === z", "0", 2, head + " if (a === z) return 0")
    s.step("a-null", "return", "a === null", "-1", 3, "if (a === null) return -1")
    s.step("z-null", "return", "z === null", "1", 4, "if (z === null) return 1")
    s.step("both-arbitrary", "next", "a.kind === 'arbitrary' && z.kind === 'arbitrary'", "-", 5,
           "if (a.kind === 'arbitrary' && z.kind === 'arbitrary') {")
    s.arm("a-arbitrary", "return", "a.kind === 'arbitrary'", "1", 6,
          "} else if (a.kind === 'arbitrary') { return 1")
    s.arm("z-arbitrary", "return", "z.kind === 'arbitrary'", "-1", 6,
          "} else if (z.kind === 'arbitrary') { return -1")
    s.arm("neither-arbitrary", "next", "else", "-", 6,
          "} else if (z.kind === 'arbitrary') { return -1 }")
    s.step("arbitrary-selector-less", "return", "a.selector < z.selector", "-1", 6,
           "return a.selector < z.selector ? -1 : 1")
    s.arm("arbitrary-selector-greater", "return", "else", "1", 6,
          "return a.selector < z.selector ? -1 : 1")
    s.step("root-orders", "set", "-",
           "let aOrder = this.variants.get(a.root)!.order\n"
           "let zOrder = this.variants.get(z.root)!.order\n"
           "let orderedByVariant = aOrder - zOrder", 7,
           "let aOrder = this.variants.get(a.root)!.order\n"
           "let zOrder = this.variants.get(z.root)!.order\n"
           "let orderedByVariant = aOrder - zOrder")
    s.step("root-order", "return", "orderedByVariant !== 0", "orderedByVariant", 8,
           "if (orderedByVariant !== 0) return orderedByVariant")
    s.step("both-compound", "next", "a.kind === 'compound' && z.kind === 'compound'", "-", 9,
           "if (a.kind === 'compound' && z.kind === 'compound') {")
    s.arm("not-both-compound", "next", "else", "-", 14,
          "if (a.kind === 'compound' && z.kind === 'compound') {")
    s.step("compound-inner-compare", "set", "-", "let order = this.compare(a.variant, z.variant)", 10,
           "let order = this.compare(a.variant, z.variant)")
    s.step("compound-inner-order", "return", "order !== 0", "order", 11,
           "if (order !== 0) return order")
    s.step("both-modifiers", "next", "a.modifier && z.modifier", "-", 12,
           "if (a.modifier && z.modifier) {")
    s.arm("a-modifier", "return", "a.modifier", "1", 13,
          "} else if (a.modifier) { return 1")
    s.arm("z-modifier", "return", "z.modifier", "-1", 13,
          "} else if (z.modifier) { return -1")
    s.arm("no-modifier", "return", "else", "0", 13,
          "} else { return 0 }")
    s.step("modifier-less", "return", "a.modifier.value < z.modifier.value", "-1", 13,
           "return a.modifier.value < z.modifier.value ? -1 : 1")
    s.arm("modifier-greater", "return", "else", "1", 13,
          "return a.modifier.value < z.modifier.value ? -1 : 1")
    s.step("group-compare-fn-lookup", "set", "-", "let compareFn = this.compareFns.get(aOrder)", 14,
           "let compareFn = this.compareFns.get(aOrder)")
    s.step("group-compare-fn", "return", "compareFn !== undefined", "compareFn(a, z)", 15,
           "if (compareFn !== undefined) return compareFn(a, z)")
    s.step("root-name-differs", "next", "a.root !== z.root", "-", 16,
           "if (a.root !== z.root) return a.root < z.root ? -1 : 1")
    s.arm("root-name-equal", "next", "else", "-", 17,
          "if (a.root !== z.root) return a.root < z.root ? -1 : 1")
    s.step("root-name-less", "return", "a.root < z.root", "-1", 17,
           "if (a.root !== z.root) return a.root < z.root ? -1 : 1")
    s.arm("root-name-greater", "return", "else", "1", 17,
          "if (a.root !== z.root) return a.root < z.root ? -1 : 1")
    s.step("functional-values", "set", "-",
           "let aValue = (a as Extract<Variant, { kind: 'functional' }>).value\n"
           "let zValue = (z as Extract<Variant, { kind: 'functional' }>).value", 18,
           "let aValue = (a as Extract<Variant, { kind: 'functional' }>).value\n"
           "let zValue = (z as Extract<Variant, { kind: 'functional' }>).value")
    s.step("a-value-null", "return", "aValue === null", "-1", 19, "if (aValue === null) return -1")
    s.step("z-value-null", "return", "zValue === null", "1", 20, "if (zValue === null) return 1")
    s.step("a-arbitrary-value", "return", "aValue.kind === 'arbitrary' && zValue.kind !== 'arbitrary'", "1", 21,
           "if (aValue.kind === 'arbitrary' && zValue.kind !== 'arbitrary') return 1")
    s.step("z-arbitrary-value", "return", "aValue.kind !== 'arbitrary' && zValue.kind === 'arbitrary'", "-1", 22,
           "if (aValue.kind !== 'arbitrary' && zValue.kind === 'arbitrary') return -1")
    s.step("value-less", "return", "aValue.value < zValue.value", "-1", "-",
           "return aValue.value < zValue.value ? -1 : 1")
    s.arm("value-greater", "return", "else", "1", "-",
          "return aValue.value < zValue.value ? -1 : 1")
    return s


def scope_breakpoint_variants() -> Scope:
    head = (
        "function compareBreakpointVariants(\n"
        "a: Variant,\n"
        "z: Variant,\n"
        "direction: 'asc' | 'desc',\n"
        "lookup: { get(v: Variant): string | null },\n"
        ") {"
    )
    s = Scope("breakpoint-variants", "src/variants.ts", (head, None))
    s.step("identity", "return", "a === z", "0", 2, head + " if (a === z) return 0")
    s.step("a-value-null", "return", "aValue === null", "direction === 'asc' ? -1 : 1", 3,
           "if (aValue === null) return direction === 'asc' ? -1 : 1")
    s.step("z-value-null", "return", "zValue === null", "direction === 'asc' ? 1 : -1", 4,
           "if (zValue === null) return direction === 'asc' ? 1 : -1")
    s.step("breakpoint-compare", "return", "-", "compareBreakpoints(aValue, zValue, direction)", "-",
           "return compareBreakpoints(aValue, zValue, direction)")
    return s


def scope_breakpoint_compare() -> Scope:
    s = Scope("breakpoint-compare", "src/utils/compare-breakpoints.ts", ("export function compareBreakpoints(", None))
    s.step("identity", "return", "a === z", "0", 2, "if (a === z) return 0")
    s.step("a-bucket-unit", "set", "aIsCssFunction === -1", "a.replace(/[\\d.]+/g, '')", 3,
           "aIsCssFunction === -1 ? a.replace(/[\\d.]+/g, '') : a.slice(0, aIsCssFunction)")
    s.arm("a-bucket-function", "set", "else", "a.slice(0, aIsCssFunction)", 3,
          "aIsCssFunction === -1 ? a.replace(/[\\d.]+/g, '') : a.slice(0, aIsCssFunction)")
    s.step("z-bucket-unit", "set", "zIsCssFunction === -1", "z.replace(/[\\d.]+/g, '')", 4,
           "zIsCssFunction === -1 ? z.replace(/[\\d.]+/g, '') : z.slice(0, zIsCssFunction)")
    s.arm("z-bucket-function", "set", "else", "z.slice(0, zIsCssFunction)", 4,
          "zIsCssFunction === -1 ? z.replace(/[\\d.]+/g, '') : z.slice(0, zIsCssFunction)")
    s.step("bucket-equal", "value", "aBucket === zBucket", "0", 6,
           "(aBucket === zBucket ? 0 : aBucket < zBucket ? -1 : 1) ||")
    s.arm("bucket-less", "value", "aBucket < zBucket", "-1", 6,
          "(aBucket === zBucket ? 0 : aBucket < zBucket ? -1 : 1) ||")
    s.arm("bucket-greater", "value", "else", "1", 6,
          "(aBucket === zBucket ? 0 : aBucket < zBucket ? -1 : 1) ||")
    s.step("value-asc", "value", "direction === 'asc'", "parseFloat(a) - parseFloat(z)", 6,
           "(direction === 'asc' ? parseFloat(a) - parseFloat(z) : parseFloat(z) - parseFloat(a))")
    s.arm("value-desc", "value", "else", "parseFloat(z) - parseFloat(a)", 6,
          "(direction === 'asc' ? parseFloat(a) - parseFloat(z) : parseFloat(z) - parseFloat(a))")
    s.step("nan-order", "next", "Number.isNaN(order)", "-", 7, "if (Number.isNaN(order)) {")
    s.arm("not-nan", "next", "else", "-", 8, "if (Number.isNaN(order)) {")
    s.step("nan-lexical-less", "return", "a < z", "-1", 8, "return a < z ? -1 : 1")
    s.arm("nan-lexical-greater", "return", "else", "1", 8, "return a < z ? -1 : 1")
    s.step("order", "return", "-", "order", "-", "return order")
    return s


def scope_natural_compare() -> Scope:
    s = Scope("natural-compare", "src/utils/compare.ts", ("export function compare(a: string, z: string) {", None))
    s.step("lengths", "set", "-", "let aLen = a.length\nlet zLen = z.length", 2,
           "let aLen = a.length\nlet zLen = z.length")
    s.step("min-length-shorter", "set", "aLen < zLen", "aLen", 3, "let minLen = aLen < zLen ? aLen : zLen")
    s.arm("min-length-longer", "set", "else", "zLen", 3, "let minLen = aLen < zLen ? aLen : zLen")
    s.step("index-loop", "loop", "i < minLen", "i++", 16, "for (let i = 0; i < minLen; i++) {")
    s.step("char-codes", "set", "-", "let aCode = a.charCodeAt(i)\nlet zCode = z.charCodeAt(i)", 4,
           "let aCode = a.charCodeAt(i)\nlet zCode = z.charCodeAt(i)")
    s.step("both-digit-runs", "next", "aCode >= ZERO && aCode <= NINE && zCode >= ZERO && zCode <= NINE", "-", 5,
           "if (aCode >= ZERO && aCode <= NINE && zCode >= ZERO && zCode <= NINE) {")
    s.arm("not-both-digit-runs", "next", "else", "-", 14,
          "if (aCode >= ZERO && aCode <= NINE && zCode >= ZERO && zCode <= NINE) {")
    s.step("digit-run-start", "set", "-",
           "let aStart = i\nlet aEnd = i + 1\nlet zStart = i\nlet zEnd = i + 1\naCode = a.charCodeAt(aEnd)", 6,
           "let aStart = i\nlet aEnd = i + 1\nlet zStart = i\nlet zEnd = i + 1\naCode = a.charCodeAt(aEnd)")
    s.step("consume-a", "loop", "aCode >= ZERO && aCode <= NINE", "aCode = a.charCodeAt(++aEnd)", 7,
           "while (aCode >= ZERO && aCode <= NINE) aCode = a.charCodeAt(++aEnd)")
    s.step("consume-z-start", "set", "-", "zCode = z.charCodeAt(zEnd)", 8, "zCode = z.charCodeAt(zEnd)")
    s.step("consume-z", "loop", "zCode >= ZERO && zCode <= NINE", "zCode = z.charCodeAt(++zEnd)", 9,
           "while (zCode >= ZERO && zCode <= NINE) zCode = z.charCodeAt(++zEnd)")
    s.step("digit-numbers", "set", "-",
           "let aNumber = a.slice(aStart, aEnd)\n"
           "let zNumber = z.slice(zStart, zEnd)\n"
           "let diff = Number(aNumber) - Number(zNumber)", 10,
           "let aNumber = a.slice(aStart, aEnd)\n"
           "let zNumber = z.slice(zStart, zEnd)\n"
           "let diff = Number(aNumber) - Number(zNumber)")
    s.step("digit-diff", "return", "diff", "diff", 11, "if (diff) return diff")
    s.step("equal-number-less", "return", "aNumber < zNumber", "-1", 12, "if (aNumber < zNumber) return -1")
    s.step("equal-number-greater", "return", "aNumber > zNumber", "1", 13, "if (aNumber > zNumber) return 1")
    s.step("digit-run-continue", "continue", "-", "-", "back", "continue } if (aCode === zCode) continue")
    s.step("same-char", "continue", "aCode === zCode", "-", "back", "if (aCode === zCode) continue")
    s.step("char-code-diff", "return", "-", "aCode - zCode", "-", "return aCode - zCode")
    s.step("shorter-first", "return", "-", "a.length - z.length", "-", "return a.length - z.length")
    return s


def scope_rule_sort() -> Scope:
    s = Scope("rule-sort", "src/compile.ts", ("astNodes.sort((a, z) => {", None))
    s.step("sorting-entries", "set", "-",
           "let aSorting = nodeSorting.get(a)!\nlet zSorting = nodeSorting.get(z)!", 2,
           "let aSorting = nodeSorting.get(a)!\nlet zSorting = nodeSorting.get(z)!")
    s.step("variant-mask-differs", "return", "aSorting.variants - zSorting.variants !== 0n",
           "Number(aSorting.variants - zSorting.variants)", 3,
           "if (aSorting.variants - zSorting.variants !== 0n) { return Number(aSorting.variants - zSorting.variants) }")
    s.step("offset-init", "set", "-", "let offset = 0", 4, "let offset = 0")
    s.step("offset-loop", "loop",
           "offset < aSorting.properties.order.length && "
           "offset < zSorting.properties.order.length && "
           "aSorting.properties.order[offset] === zSorting.properties.order[offset]",
           "offset += 1", 5,
           "while (offset < aSorting.properties.order.length && "
           "offset < zSorting.properties.order.length && "
           "aSorting.properties.order[offset] === zSorting.properties.order[offset] ) { offset += 1 }")
    s.step("property-difference", "yield", "-",
           "(aSorting.properties.order[offset] ?? Infinity) - (zSorting.properties.order[offset] ?? Infinity)", 7,
           "return ( (aSorting.properties.order[offset] ?? Infinity) - "
           "(zSorting.properties.order[offset] ?? Infinity) ||")
    s.step("declaration-count", "yield", "-", "zSorting.properties.count - aSorting.properties.count", 7,
           "zSorting.properties.count - aSorting.properties.count ||")
    s.step("candidate-compare", "yield", "-", "compare(aSorting.candidate, zSorting.candidate)", "-",
           "compare(aSorting.candidate, zSorting.candidate)")
    return s


def scope_property_sort() -> Scope:
    s = Scope("property-sort", "src/compile.ts", ("function getPropertySort(nodes: AstNode[]) {", None))
    s.step("queue-loop", "loop", "q.length > 0", "let node = q.shift()!", 12,
           "while (q.length > 0) { let node = q.shift()!")
    s.step("declaration", "next", "node.kind === 'declaration'", "-", 3,
           "if (node.kind === 'declaration') { if (node.value === undefined) continue")
    s.arm("not-declaration", "next", "else", "-", 11,
          "if (node.kind === 'declaration') { if (node.value === undefined) continue")
    s.step("empty-value", "continue", "node.value === undefined", "-", "back",
           "if (node.value === undefined) continue")
    s.step("count", "set", "-", "count++", 5, "count++")
    s.step("seen-tw-sort", "continue", "seenTwSort", "-", "back", "if (seenTwSort) continue")
    s.step("tw-sort-property", "next", "node.property === '--tw-sort'", "-", 7, "if (node.property === '--tw-sort') {")
    s.arm("not-tw-sort-property", "next", "else", "-", 9, "if (node.property === '--tw-sort') {")
    s.step("tw-sort-index", "set", "-", "let idx = GLOBAL_PROPERTY_ORDER.indexOf(node.value ?? '')", 8,
           "let idx = GLOBAL_PROPERTY_ORDER.indexOf(node.value ?? '')")
    s.step("tw-sort-valid", "continue", "idx !== -1", "order.add(idx)\nseenTwSort = true", "back",
           "if (idx !== -1) { order.add(idx) seenTwSort = true continue }")
    s.arm("tw-sort-invalid", "next", "else", "-", 9, "if (idx !== -1) { order.add(idx) seenTwSort = true continue }")
    s.step("declared-index", "set", "-", "let idx = GLOBAL_PROPERTY_ORDER.indexOf(node.property)", 10,
           "let idx = GLOBAL_PROPERTY_ORDER.indexOf(node.property)")
    s.step("declared-valid", "set", "idx !== -1", "order.add(idx)", "back", "if (idx !== -1) order.add(idx)")
    s.arm("declared-unknown", "next", "else", "-", "back", "if (idx !== -1) order.add(idx)")
    s.step("nested-nodes", "set", "node.kind === 'rule' || node.kind === 'at-rule'",
           "for (let child of node.nodes) {\nq.push(child)\n}", "back",
           "} else if (node.kind === 'rule' || node.kind === 'at-rule') { for (let child of node.nodes) { q.push(child) } }")
    s.arm("other-node-kind", "next", "else", "-", "back",
          "} else if (node.kind === 'rule' || node.kind === 'at-rule') { for (let child of node.nodes) { q.push(child) } }")
    s.step("sorted-result", "return", "-", "order: Array.from(order).sort((a, z) => a - z),\ncount", "-",
           "return { order: Array.from(order).sort((a, z) => a - z), count, }")
    return s


def scope_variant_rank() -> Scope:
    s = Scope("variant-rank", "src/design-system.ts", ("getVariantOrder() {", None))
    s.step("cache-hit", "return",
           "cachedVariantOrder !== null && cachedVariantOrderSize === parsedVariants.size",
           "cachedVariantOrder", 2,
           "if (cachedVariantOrder !== null && cachedVariantOrderSize === parsedVariants.size) { return cachedVariantOrder }")
    s.step("parsed-variants", "set", "-", "let variants = Array.from(parsedVariants.values())", 3,
           "let variants = Array.from(parsedVariants.values())")
    s.step("sort-by-compare", "set", "-", "variants.sort((a, z) => this.variants.compare(a, z))", 4,
           "variants.sort((a, z) => this.variants.compare(a, z))")
    s.step("order-map", "set", "-", "let order = new Map<Variant, number>()", 5,
           "let order = new Map<Variant, number>()")
    s.step("prev-variant-init", "set", "-", "let prevVariant: Variant | undefined = undefined", 6,
           "let prevVariant: Variant | undefined = undefined")
    s.step("index-init", "set", "-", "let index: number = 0", 7, "let index: number = 0")
    s.step("variants-loop", "loop", "for (let variant of variants)", "-", 12, "for (let variant of variants) {")
    s.step("skip-null", "continue", "variant === null", "-", "back", "if (variant === null) { continue }")
    s.step("new-index", "set",
           "prevVariant !== undefined && this.variants.compare(prevVariant, variant) !== 0", "index++", 10,
           "if (prevVariant !== undefined && this.variants.compare(prevVariant, variant) !== 0) { index++ }")
    s.step("set-order", "set", "-", "order.set(variant, index)", 11, "order.set(variant, index)")
    s.step("prev-variant-advance", "set", "-", "prevVariant = variant", "back", "prevVariant = variant")
    s.step("cache-store", "set", "-",
           "cachedVariantOrder = order\ncachedVariantOrderSize = parsedVariants.size", 13,
           "cachedVariantOrder = order\ncachedVariantOrderSize = parsedVariants.size")
    s.step("return-order", "return", "-", "order", "-", "return order")
    return s


def scope_variant_mask() -> Scope:
    s = Scope("variant-mask", "src/compile.ts",
              ("let variantOrderMap = matches.size > 1", "astNodes.push(node)"))
    s.step("variant-order-map", "set", "matches.size > 1", "designSystem.getVariantOrder()", 2,
           "let variantOrderMap = matches.size > 1 ? designSystem.getVariantOrder() : null")
    s.arm("no-variant-order-map", "set", "else", "null", 2,
          "let variantOrderMap = matches.size > 1 ? designSystem.getVariantOrder() : null")
    s.step("matches-loop", "loop", "for (let [rawCandidate, candidates] of matches)", "-", 8,
           "for (let [rawCandidate, candidates] of matches) {")
    s.step("candidates-loop", "loop", "for (let candidate of candidates)", "-", 2,
           "for (let candidate of candidates) {")
    s.step("skip-empty-rules", "continue", "rules.length === 0", "-", "back", "if (rules.length === 0) continue")
    s.step("rules-loop", "loop", "for (let { node, propertySort } of rules)", "-", 3,
           "for (let { node, propertySort } of rules) {")
    s.step("variant-order-init", "set", "-", "let variantOrder = 0n", 7, "let variantOrder = 0n")
    s.step("map-present", "next", "variantOrderMap !== null", "-", 8, "if (variantOrderMap !== null) {")
    s.arm("map-absent", "next", "else", "-", 9, "if (variantOrderMap !== null) {")
    s.step("variants-loop", "loop", "for (let variant of candidate.variants)",
           "variantOrder |= 1n << BigInt(variantOrderMap.get(variant)!)", 9,
           "for (let variant of candidate.variants) { variantOrder |= 1n << BigInt(variantOrderMap.get(variant)!) }")
    s.step("node-sorting", "set", "-",
           "nodeSorting.set(node, { properties: propertySort, variants: variantOrder, "
           "candidate: rawCandidate, })", 5,
           "nodeSorting.set(node, { properties: propertySort, variants: variantOrder, "
           "candidate: rawCandidate, })")
    return s


def all_scopes() -> list[Scope]:
    return [
        scope_compare(),
        scope_breakpoint_variants(),
        scope_breakpoint_compare(),
        scope_natural_compare(),
        scope_rule_sort(),
        scope_property_sort(),
        scope_variant_rank(),
        scope_variant_mask(),
    ]


def anchor_pattern(anchor: str) -> re.Pattern[str]:
    """把 anchor 拆成标识符与单个标点拼成正则：之间允许任意空白（含被清空的注释），但不嵌在更长的标识符里。"""
    parts = []
    for token in re.findall(r"[\w$]+|[^\w$\s]", anchor):
        escaped = re.escape(token)
        if re.match(r"[\w$]", token):
            escaped = r"(?<![\w$])" + escaped
        if re.search(r"[\w$]$", token):
            escaped = escaped + r"(?![\w$])"
        parts.append(escaped)
    return re.compile(r"\s*".join(parts))


def find_anchor(clean: str, anchor: str, label: str, after: int = 0) -> tuple[int, int]:
    pattern = anchor_pattern(anchor)
    matches = list(pattern.finditer(clean, after))
    if len(matches) != 1:
        raise ExtractError(f"{label}: 锚点 {anchor!r} 在源码里出现 {len(matches)} 次，应恰好一次")
    return matches[0].start(), matches[0].end()


def region_lines(clean: str, code: str, scope: Scope) -> tuple[int, int]:
    start_anchor, end_anchor = scope.region
    start, _ = find_anchor(clean, start_anchor, scope.name)
    if end_anchor is not None:
        end, _ = find_anchor(clean, end_anchor, scope.name, start)
        return line_of(clean, start), line_of(clean, end)
    opening = re.compile(r"\)\s*(?:=>)?\s*\{").search(code, start)
    if opening is None:
        raise ExtractError(f"{scope.name}: 找不到函数体的起始花括号")
    close = match_bracket(code, opening.end() - 1, "{", "}")
    return line_of(clean, start), line_of(clean, close)


def validate_scope(scope: Scope) -> None:
    steps: dict[int, list[DecisionRow]] = {}
    for row in scope.rows:
        steps.setdefault(row.step, []).append(row)
    if sorted(steps) != list(range(1, len(steps) + 1)):
        raise ExtractError(f"{scope.name}: step 必须从 1 起连续")
    for number, rows in steps.items():
        arms = [row.arm for row in rows]
        if arms == [0]:
            continue
        if arms != list(range(1, len(rows) + 1)):
            raise ExtractError(f"{scope.name} 第 {number} 步：arm 必须从 1 起连续")
        if len(rows) > 1 and rows[-1].guard != "else":
            raise ExtractError(f"{scope.name} 第 {number} 步：多行的一步必须以 else 结尾")
        for row in rows[:-1]:
            if row.guard in ("-", "else"):
                raise ExtractError(f"{scope.name} 第 {number} 步：只有最后一行可以是 else 或无条件")
    seen_loop = False
    keys: set[str] = set()
    for row in scope.rows:
        if row.kind not in KINDS:
            raise ExtractError(f"{scope.name}.{row.key}: 未知的 kind {row.kind!r}")
        if row.key in keys:
            raise ExtractError(f"{scope.name}: key {row.key!r} 重复")
        keys.add(row.key)
        if row.exit not in ("-", "back") and not 1 <= int(row.exit) <= len(steps):
            raise ExtractError(f"{scope.name}.{row.key}: exit {row.exit} 不是本 scope 的 step")
        if row.exit == "back" and not seen_loop:
            raise ExtractError(f"{scope.name}.{row.key}: back 之前没有 loop 行")
        if row.kind == "loop":
            seen_loop = True
        if row.kind in ("return", "set", "value", "yield") and row.result == "-":
            raise ExtractError(f"{scope.name}.{row.key}: kind {row.kind} 需要 result")
        if row.kind == "loop" and row.guard in ("-", "else"):
            raise ExtractError(f"{scope.name}.{row.key}: loop 需要循环条件")


def extract_decisions(sources: dict[str, str]) -> list[list[str]]:
    rows: list[list[str]] = []
    for scope in all_scopes():
        validate_scope(scope)
        text = sources[scope.file]
        clean = blank_comments(text)
        code = blank_strings(clean)
        claimed: set[int] = set()
        for row in scope.rows:
            label = f"{scope.name}.{row.key}"
            start, end = find_anchor(clean, row.anchor, label)
            source = text[start:end]
            normalized = normalize(source)
            if row.guard not in ("-", "else") and normalize(row.guard) not in normalized:
                raise ExtractError(f"{label}: guard {row.guard!r} 不在 anchor 里")
            if row.result != "-":
                for statement in row.result.split("\n"):
                    if normalize(statement) not in normalized:
                        raise ExtractError(f"{label}: result {statement!r} 不在 anchor 里")
            first = line_of(clean, start)
            claimed.update(range(first, line_of(clean, end) + 1))
            rows.append([
                str(row.step), str(row.arm), scope.name, row.key, row.kind,
                row.guard, row.result, row.exit, source, scope.file, str(first),
            ])
        first_line, last_line = region_lines(clean, code, scope)
        lines = clean.split("\n")
        for number in range(first_line, last_line + 1):
            if KEYWORDS.search(lines[number - 1]) and number not in claimed:
                raise ExtractError(
                    f"{scope.name}: 第 {number} 行含控制流关键字却没有任何行覆盖：{lines[number - 1].strip()!r}"
                )
    return rows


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
    for number, line in enumerate(blank_comments(text).splitlines(), 1):
        match = re.match(r"^\s*'([A-Za-z0-9_-]+)',\s*$", line)
        if match:
            rows.append([str(len(rows)), match.group(1), str(number)])
    if not rows:
        raise ExtractError("property-order.ts 里没有找到属性条目")
    return rows


def extract_variant_order(text: str, breakpoint_keys: list[str]) -> list[list[str]]:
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
            names = [head.group(1)]
        else:
            before = clean[: match.start()]
            namespace = re.findall(r"theme\.namespace\('(--[a-z-]+)'\)", before)
            if not namespace:
                raise ExtractError(f"第 {line_of(clean, match.start())} 行的注册名来自主题但找不到命名空间")
            theme = namespace[-1]
            # 名字来自主题键的注册按 theme.css 里的键顺序逐个列出。
            if theme == "--breakpoint":
                names = breakpoint_keys
            else:
                names = [f"@theme({theme})"]
        if inside is not None:
            order = int(inside["order"])
        else:
            order = last_order + 1
        last_order = order
        for name in names:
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


def extract_natural_compare_vectors(text: str) -> list[list[str]]:
    clean = blank_comments(text)
    rows: list[list[str]] = []
    pair = re.compile(r"(?m)^[ \t]*\['([^']*)', '([^']*)', (LESS|EQUAL|GREATER)\],\s*$")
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
    row = re.compile(r"(?m)^[ \t]*\['([^']+)', '([^']+)'\],\s*$")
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
        # 只读钉住 commit 的 blob：工作区的改动不影响提取结果。
        spec = f"{PINNED_COMMIT}:{PKG}/{relative}"
        try:
            blob = subprocess.run(
                ["git", "-C", str(ref), "show", spec],
                check=True, capture_output=True,
            ).stdout
        except (OSError, subprocess.CalledProcessError) as error:
            raise ExtractError(f"无法从克隆读取 {spec}：{error}") from error
        return blob.decode("utf-8"), hashlib.sha256(blob).hexdigest()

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

    theme_rows = extract_theme(sources["theme.css"])
    breakpoint_keys = [
        row[1][len("--breakpoint-"):]
        for row in theme_rows
        if row[0] == "default" and row[1].startswith("--breakpoint-")
    ]
    if not breakpoint_keys:
        raise ExtractError("theme.css 里没有 --breakpoint-* 键")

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
                "theme 列是组内比较函数读取的主题命名空间；名字来自主题键的断点变体按 theme.css 的 --breakpoint-* 顺序列出。"]),
        extract_variant_order(sources["src/variants.ts"], breakpoint_keys),
    )
    decision_tables = {
        "variant-compare.tsv": ("src/variants.ts", ("compare", "breakpoint-variants")),
        "rule-sort.tsv": ("src/compile.ts", ("variant-mask", "rule-sort", "property-sort")),
        "natural-compare.tsv": ("src/utils/compare.ts", ("natural-compare",)),
        "breakpoint-compare.tsv": ("src/utils/compare-breakpoints.ts", ("breakpoint-compare",)),
        "variant-rank.tsv": ("src/design-system.ts", ("variant-rank",)),
    }
    decision_rows = extract_decisions(sources)
    for name, (relative, scopes) in decision_tables.items():
        rows = [row for row in decision_rows if row[2] in scopes]
        tables[name] = render(
            header(name[:-4], f"{PKG}/{relative}", digests[relative],
                   ["step", "arm", "scope", "key", "kind", "guard", "result", "exit", "source", "file", "line"],
                   ["行按 (step, arm) 升序求值；arm 为 0 的行没有 guard；kind 与 exit 的含义见 data/README.md；",
                    "source 是源码里唯一出现的片段，换行写成 `\\n`。"]),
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
        theme_rows,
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
