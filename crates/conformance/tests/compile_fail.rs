//! 通过公开 `zenui` facade 编译失败用例，固定编译期诊断。
//!
//! 用例只使用 `zenui` 的公开路径。`.stderr` 由本 crate 的 trybuild 工程生成：
//! `zenui` 是路径依赖，诊断中的依赖源码位置显示为 `$WORKSPACE/src/...`，错误
//! 文本与根 facade 的用例一致。用例与 `.stderr` 的维护方式见
//! `docs/实现/验证重点.md` 的「编译失败测试」。
//!
//! 测试函数名与根 facade 的 harness 相同：`windows-test` job 用
//! `--skip public_macro_inputs_compile_or_emit_expected_diagnostics` 跳过
//! trybuild 的嵌套构建；重命名会让 Windows CI 重新承担这份成本。

#[test]
fn public_macro_inputs_compile_or_emit_expected_diagnostics() {
    let cases = trybuild::TestCases::new();
    cases.pass("tests/compile_fail/pass/*.rs");
    cases.compile_fail("tests/compile_fail/*.rs");
}
