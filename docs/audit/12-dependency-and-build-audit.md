# 依赖、构建与发布

## 基线与规模

`Cargo.lock` 共 963 个包版本、824 个不同包名，105 个包名同时锁住多个版本。该数字包含平台、开发及构建依赖。用 `cargo tree --locked --offline --target aarch64-apple-darwin -e normal --prefix none --format '{p}'` 去重后，macOS ARM64 常规展开为 571 个包版本、523 个包名，包含构建这些库所需的过程宏。固定 GPUI 子模块提交为 `2e75b3bab5c8663a718c89ccad5c3ad04d417547`，Kit 0.7.3，GPUI 快照 0.3.9。Intel macOS metadata 离线可解，Windows MSVC metadata 离线缺 `vswhom 0.1.0` 的本机源码缓存；锁文件及 CI 仍明确记录 Windows 目标。

| 范围 | 观察与取舍 |
| --- | --- |
| Chromium 导出 | `chromiumoxide_cdp 0.9.1` 只经 `chromiumoxide` 进入应用，独立 Release 构建中是末段的长编译单元。代价换来 PDF、PNG 和打印三条共享的类型化 DevTools 接口。若编辑器发行变体不需要导出，可先用独立 feature 原型量构建和体积，保留默认发行功能与系统浏览器错误提示 |
| HTTP／AI | `reqwest` 由 Velora、yoagent、Chromium 导出共同启用，特性经 Cargo 合并后确有 HTTP/2、系统代理、SOCKS 和流。评估体积时必须按依赖边反推，单改 Velora 的 `default-features` 通常达不到预期 |
| 语法高亮 | Cargo 特性划分 core、official、config。CI 编译三族组合，默认发行选全部语法。单减 grammar 的价值需用链接体积、冷构建和具体语言样本验收 |
| 重复版本 | `cssparser` 有 0.36／0.37／0.38，Velora 的 0.37 有直接消费，另两个由不同依赖带入。`base64 0.23.1` 已复用于 Mermaid；两个 resvg 版本来自平台／依赖分支，需用目标真实图判断。先测编译时间和最终尺寸，再考虑同步小版本；直接统一平台库、serde 或 FFI 版本可能扩大回归 |
| WASM／平台及图表 | Windows 绑定多版本与 macOS 图谱不同，锁文件计数不足以判断实际编译。Mermaid 已显式选特性，保留未选 ELK 与对应逻辑的现有边界 |

本机 Rust 1.99.0。Debug 应用二进制 224,880,632 字节（214.5 MiB），包含 debug 信息。按现有 Release 选项 `opt-level=3`、`codegen-units=1`、全 LTO、strip、panic=abort 生成应用 60,502,896 字节（57.7 MiB），命令 `cargo build --locked --offline --release -j 3` 报 10m19s。Debug 已有缓存，`cargo build --locked --offline` 报 2.25s，是增量检查时间。两者的体积与构建时间来自不同构建条件，未执行 LTO/并行代码生成 A/B。

### DEP-01 · P1 · 更新已解析的 TLS 与 HTTP/2 修复版本

**验证状态**为锁定版本对公告匹配及活跃依赖确认。OSV 精确查了 956 个公开 crates.io 包版本，返回 21 个包、43 个 ID，后者包含同一问题的 RustSec／GHSA 别名与维护状态条目。macOS ARM64 的正常 Cargo 树中有 14 个匹配包名，实际可达继续受 feature、API 和输入类型限定。

- `rustls 0.23.43`、`rustls-webpki 0.103.14`、`h2 0.4.15` 出现在当前 Reqwest/Hyper 的常规图，Velora 远程图片、更新和 AI 客户端都使用该网络栈。优先单独评估修订版本，目标至少覆盖 RustSec 对该系列公布的 `rustls >=0.23.46`、`rustls-webpki >=0.103.16` 和 `h2 >=0.4.16`，再以锁文件重扫和实际编译确认。基线 Rustls 特性中没有 Brotli 公告所需的特性，源码也未证实 TLS 会话值进入 Debug 日志。 [Rustls 公告](https://rustsec.org/advisories/RUSTSEC-2026-0349.html) · [证书验证公告](https://rustsec.org/advisories/RUSTSEC-2026-0382.html) · [h2 公告](https://rustsec.org/advisories/RUSTSEC-2026-0258.html)
- `pulldown-cmark 0.13.4` 两条公告都要求 `ENABLE_WIKILINKS`。实际 `src/export/html.rs:markdown_options` 显式列举选项，未启用该 flag。编辑器自行解析 wiki 链接，`Options::all()` 只在查到的测试调用。可列入独立补丁升级，维持导出事件流与产品扩展的语义快照。 [0414 公告](https://rustsec.org/advisories/RUSTSEC-2026-0414.html) · [0433 公告](https://rustsec.org/advisories/RUSTSEC-2026-0433.html)
- `quinn-proto`／`quinn-udp` 有锁文件命中，当前 ARM64 `cargo tree -e normal` 无活跃路径；`tokio`、`heapless`、`rustix` 和 `url` 等仍需逐个判断使用的 API 和平台，维护告警如 `chrono`、`rustybuzz` 另评估迁移。此处的验证是防护性版本与调用范围核对。

实现成本低至中等，由 lock-only 更新可解性决定。保持已固定的核心依赖，优先尝试补丁级解决。用三平台构建、远程图片本地测试端点、代理配置、证书校验、更新校验和 AI 兼容端点回归验收。复查发布包的依赖可达性，保存版本和临时豁免的依据。 [OSV 原始结果](osv-lockfile.json) · [OSV API](https://google.github.io/osv.dev/api/)

### DEP-02 · P2 · macOS 未来工具链兼容与测试链接警告

`cargo report future-incompatibilities` 指向 `block 0.1.6` 的 FFI 静态 `_NSConcreteStackBlock` 未居留类型，依赖链来自应用及 GPUI 的 Cocoa、Metal。当前构建通过并重复报告警告。测试二进制另报告 `__eh_frame` 超过 compact unwind 表编码限制。评估独立小补丁或上游 bindings 升级前，先在 macOS ARM64 和 Intel 检验剪贴板、窗口与字体；对链接警告先 A/B 证据与回溯可用性。应用栈的调试信息仍有诊断价值。验收以默认稳定工具链构建和测试无警告、两架构原生功能通过为准。

### DEP-03 · P2 · 固定源码的构建仍依赖漂移的工具与发布材料

CI 和发布通过 `--locked`、固定子模块及平台矩阵约束依赖。工具链用滚动 stable、runner 镜像与 Actions 用公开标签，Windows 打包运行时安装 NSIS。macOS 打包未签名、公证，更新器的主验证是发布来源和 GitHub asset SHA-256，校验保护下载字节完整性。两平台打包脚本构建、复制产物与应用资源，未见由锁文件生成并随包分发的统一第三方归属清单。macOS metadata 主要为 MIT/Apache/BSD/Unicode 等，另见 `cssparser` 等 MPL-2.0，内置的字体和图标也需逐项收集适用条款。

建议先让打包输出构建清单，枚举编译器、SDK、外部打包工具、Actions commit、子模块及包 SHA-256，生成带许可证和资源归属的声明，再做同构环境双构建对比。签名与公证可独立评估发布渠道。成本中等，更新节奏与跨平台证书管理是主要维护面。验收一件安装包能反查来源、依赖、归属及构建工具，离线验证清单；二进制可重复性需另测。 [发布工作流](../../.github/workflows/release.yml) · [macOS 打包](../../scripts/package-macos.sh) · [Windows 打包](../../scripts/package-windows.ps1)
