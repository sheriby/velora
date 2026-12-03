# 文本与数据安全复现

## macOS 原生恢复探针

从仓库根目录运行，同一脚本接收任意已构建的 macOS Velora 二进制。脚本对每一组创建独立的临时配置目录和模拟文档，然后启动应用、等待自动保存或观测超时。生产配置和文档路径不参与实验。

```sh
PYTHONDONTWRITEBYTECODE=1 python3 scripts/audit/macos_recovery.py target/debug/velora \
  --output /tmp/velora-audit-recovery.json
```

基线预期退出码 1，绑定会话且开启自动保存的一组可观察到外部版本被草稿替换且快照消失，两个对照组保留原文件和快照。修正后此探针应退出 0，所有三个模式均保留外部版本。见 [Debug 三组实测](../measurements/macos-recovery.json)与 [Release 三组实测](../measurements/macos-recovery-release.json)。

## 独立编码探针

从基线 checkout 的根目录运行以下命令。探针直接编译应用 `FileShape`，链接当前构建目录中由同一 Rust 工具链生成的 `encoding_rs`。如哈希变化，用对应的 `target/debug/deps/libencoding_rs-*.rlib` 路径替换 `--extern` 参数值。

```sh
probe_dir=$(mktemp -d)
rustc --edition=2024 -L dependency=target/debug/deps \
  --extern encoding_rs=target/debug/deps/libencoding_rs-9057d1d0d3ccd924.rlib \
  docs/audit/evidence/encoding-probe.rs -o "$probe_dir/encoding-probe"
"$probe_dir/encoding-probe"
```

基线 `c4d541a6`、macOS ARM64、Rust 1.99.0、`encoding_rs` 0.8.35，进程退出码 1。UTF-16 LE 与 BE 的 U+FEFF 样本均从 `"\u{feff}正文😀\r\n"` 变为 `"正文😀\r\n"`。两种端序的 U+FFFE 样本均从 `"\u{fffe}正文😀\r\n"` 变为 `"捫蝥㷘Þ\u{d00}\u{a00}"`。四个独立输入均解码错误，或在模拟编辑后已得到不一致的字节。修复后应全一致且进程退出码为 0。

在独立临时目录把应用模块复制成相同路径后，应用 [单行实验补丁](utf16-no-second-bom.patch)，保持相同编码库和探针。该实验四组均恢复预期正文及编辑后预期字节，进程退出码 0。补丁只用于验证解码行为，应用级门禁需待正式修复运行。

## 编辑器回归测试

`editor-text-audit-tests.rs` 是面向 GPUI 应用层的回归模块。将其加入相同基线的隔离 checkout 以运行，当前目录中的生产源码与默认测试模块无依赖。以下命令从工作副本根目录运行，`$audit_checkout` 指向已经准备好的隔离 checkout。

```sh
cp docs/audit/evidence/editor-text-audit-tests.rs "$audit_checkout/src/editor/tests/audit_text.rs"
mkdir -p "$audit_checkout/src/editor/tests/fixtures"
cp docs/audit/evidence/fixtures/md-*.md "$audit_checkout/src/editor/tests/fixtures/"
printf '\nmod audit_text;\n' >> "$audit_checkout/src/editor/tests.rs"
cd "$audit_checkout"
cargo test --bin velora editor::tests::audit_text -- --nocapture --test-threads=1
```

三个 Markdown 用例调用正文导入器并断言块种类、可见文本或数据模型。IME 用例按 Windows IMM 的预编辑、空取消顺序调用应用处理器，未执行原生 IME。恢复用例写入临时目录中的模拟崩溃快照及外部新版，触发会话标签合并并推进 GPUI 测试时钟，预期磁盘保留外部新版。审计基线的回归结果以 [验证报告](../16-validation-report.md) 为准。
