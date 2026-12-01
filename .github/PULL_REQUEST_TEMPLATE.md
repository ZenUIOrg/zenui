## 变更

<!-- 说明完成的行为、原因与必要的边界。 -->

## 验证

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets --locked -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] `cargo run -p xtask --locked -- check-architecture`
- [ ] `cargo run -p xtask --locked -- check-docs`

Docs:
<!-- 更新的 canonical 页面；纯重构写“无行为变化”。 -->

Verified by:
<!-- 实际执行的命令、测试名或 baseline commit。 -->

Supersedes:
<!-- 被取代的旧页或 ADR；没有写“无”。 -->
