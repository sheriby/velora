# 最终验证

## 构建与原有回归

基线 `c4d541a6ab890036f8b9ede221b20c9876965cad`，GPUI gitlink `2e75b3bab5c8663a718c89ccad5c3ad04d417547`。宿主 macOS 26.5 ARM64 / Apple M4 / 16 GiB，本机 Rust 1.99.0。构建和默认测试使用固定锁文件与本机缓存。`--offline` 保留已锁住的依赖解决方案。

| 检查 | 结果 |
| --- | --- |
| `cargo build --locked --offline` | 退出 0，增量检查 2.25s；`block 0.1.6` 未来兼容警告 |
| `cargo test --locked --offline --bin velora` | 3,297 通过，0 失败，54 忽略；测试执行 23.19s；含 `block` 和 `__eh_frame` 测试链接警告 |
| `cargo build --locked --offline --release -j 3` | 退出 0，10m19s，二进制 60,502,896 字节；`block 0.1.6` 警告 |
| CI 确定性慢组 | 按 CI 同一 `--ignored`／`--skip` 参数运行已构建测试可执行文件，35 通过、0 失败，66.66s，使用两条测试线程。重新生成的两份夹具与执行所用夹具逐字节相等 |
| `node --test tools/theme-editor/theme-editor.test.cjs scripts/generate-fixtures.test.mjs` | 22 通过，0 失败 |
| 独立 Python 基准、原生探针、监控和扫描 | Debug／Release 核心实跑、三组原生恢复、窗口探测、OSV 批量查询，语法与产物 JSON 校验通过 |
| 工作区墙钟探针 | 两种测试均通过。替换校验实际正文，滚动与标签探针记录用户操作、文档正文计数和阶段 RSS |

构建与测试执行成功。仓库要求的零警告仍有缺口，独立登记为 [DEP-02](12-dependency-and-build-audit.md)。未运行 `cargo test -p gpui`，产品基线以普通二进制与主应用测试为准。

## 已复现与独立审核

| 编号 | 验证证据 | 交叉核对 |
| --- | --- | --- |
| FS-01 | Debug 与 Release 整机应用各启动三组临时配置，及 GPUI 编辑器恢复用例。仅同路径绑定并开启自动保存的一组覆盖新版并清快照 | 动态结果与恢复路由、基线归属、两次保存校验对齐，两条对照源码与实测一致 |
| FS-02 | 实际 `FileShape`，LE／BE 各两组，基线解码／落盘字节错误；隔离补丁四组通过 | 原端序在手剥 BOM 后被库重新嗅探，交叉检查产品入口复用这一判据 |
| IME-01 | 实际 App 处理器的空取消序列移除原选区，预期断言失败 | 核对固定 Windows 后端分支；真实键盘输入法的消息组合仍需记录 |
| ARCH-01 | 代理修改路径无全进程环境安全保证 | 按固定 Hyper DNS 线程路径、Rust 标准库和 GPUI 背景工作独立核对，未触发并发故障 |
| DEP-01 | OSV 956 包查询及 Cargo 常规图 | 对照应用调用、HTTP/2 特性和 Rustls 的具体 feature 条件 |
| PERF-01 | Debug／Release 查找内核和模糊数据 | 对照 `finish_dirty`、防抖前匹配表刷新及前台高亮，后端结果没有外推为完整输入延迟 |
| PERF-02 | GPUI 测试在第一次工作区更新看到 2,501 根块，未挂待建尾 | 同一 Release 实验二进制里做 28 次新标签 A/B 和 4 次未排空编辑，分别确认正文首帧及全文自然排空；两阶段耗时一降一升 |
| PERF-03 | 250／500／1000 命中，编辑器入口各五次，最终文本逐字节验证 | 确认上限只用于列表、计划逐命中线性扫描。短采样进一步见到块事件重复进入前台搜索，样本用于确认调用链 |
| PERF-10 至 13 | 原生 90 个 A/B 进程；普通 Markdown 与 TXT 各 480 键；546 键位置与引用对照，另有同文档脚注 52 键；1,152 个稳定及滚动 CPU 帧 | 正文逐键和整篇字节、焦点、根索引、已挂载行、实际滚动与焦点树失效逐项核验；数据见[日常基准](03-benchmark-report.md) |
| RES-01 | 挂载图片后关闭唯一文档，应用资产键仍保留 | 追踪到 `App.loading_assets` 和正常失效调用；GPU 内存待实测 |
| MER-01 | 512 节点两主题，Debug 与 Release 冷／热 SVG | 对照正文和预览前台同步链与实际应用 helper，排除 GPU 阶段 |
| UI-01 | 标准 GPUI 文本通过正控，正文元素的 ID 和角色均为 None | 独立核对外层 Div 只记录焦点，框架 prepaint 的节点创建要求角色及全局 ID |

引用、补丁适用性和源码状态已核对。19 个隔离缺陷用例在预期断言处变红：文件与历史 5 条，编辑投影 2 条，替换 4 条，以及上表的 FS-01、IME-01、PERF-02、RES-01、UI-01 和 MD-01／02／03。失败只来自新增审计探针。另有独立的搜索驱逐队列探针，输入 10,000 次等长变更得到有效条目 1、正文 32 字节、驱逐队列 10,000 项。基准及隔离记录列在 [测量](measurements) 和 [复现说明](evidence/text-audit-repro.md)。

## 复跑隔离测试

以下命令从工作区根目录开始。先在已准备的隔离 checkout 中检出基线主仓和 GPUI 子模块，用 `$audit_checkout` 指向它的完整路径。注意本节的红测代码只能接入隔离测试副本。

```sh
cp docs/audit/evidence/editor-text-audit-tests.rs "$audit_checkout/src/editor/tests/audit_text.rs"
mkdir -p "$audit_checkout/src/editor/tests/fixtures"
cp docs/audit/evidence/fixtures/md-*.md "$audit_checkout/src/editor/tests/fixtures/"
printf '\nmod audit_text;\n' >> "$audit_checkout/src/editor/tests.rs"
patch -d "$audit_checkout" -p1 -i "$PWD/docs/audit/evidence/performance-probes.patch"
patch -d "$audit_checkout" -p1 -i "$PWD/scripts/audit/patches/ui-body-accessibility.patch"
cp docs/audit/evidence/workspace-performance-tests.rs "$audit_checkout/src/editor/workspace/tests/audit_performance.rs"
printf '\nmod audit_performance;\n' >> "$audit_checkout/src/editor/workspace/tests.rs"
cargo test --manifest-path "$audit_checkout/Cargo.toml" --locked --bin velora audit_ -- --nocapture --test-threads=1
```

使用同一构建输出的测试二进制。工作区两个计时用例分别用过滤器 `audit_workspace_perf_replace_all` 和 `audit_workspace_perf_tabs_and_scroll`，加参数 `--ignored --nocapture --test-threads=1`，各置于独立临时目录和 90 秒进程超时下。UTF-16 和原生恢复的对照流程见 [文本复现](evidence/text-audit-repro.md)，核心性能流程见 [基准复跑](03-benchmark-report.md#复跑)。

## 尚需实机验证

- Windows MSVC、Intel macOS 未运行原生应用、安装器、字体和输入法。Linux 无当前发布支持。跨平台判断以代码、锁文件、CI 和供应商文档为依据。
- macOS 成功观察到隔离真实窗口。当前进程没有屏幕录制或辅助功能权限，实机截图、VoiceOver 树、GPU 帧间隔、输入到显示、长期运行和图集峰值未测。界面报告另据仓库截图、token 计算及框架集成测试。
- 50 MiB 和 100 MiB 编辑器物化触发时限或峰值预算，分别保留结束原因。Release 核心操作完成全矩阵，Release 原生启动已测，Release GPUI 测试窗口已测搜索关闭的文本输入、首屏正文绘制及滚动 CPU 帧时间。物理按键至显示器呈现仍待测。
- 生产环境中的任意第三方并发改写、网络盘、权限与磁盘全满未注入；故障相关证据限定于临时数据、现有回归和源码。已知依赖公告采用精确版本和调用范围核对。
- 性能量测集中于单窗、一个编辑组及文档切换。分屏／多窗口的数据共享和生命周期有现有集成验证，长时间的原生多窗口资源采样仍需部署到性能机。

## 交付核对

报告索引覆盖全部 13 专项。问题编号与数量见[统一清单](14-issue-registry.md)，对同一外层虚拟化根因的文本与大表路径使用 PERF-05 一条记录。正式源文件、测试入口、工作流、锁文件及 GPUI 子模块没有改动；交付为独立的报告、原始采样、测试和辅助工具。后续按 [路线图](15-optimization-roadmap.md) 逐项修复与验收。

## 保存、编辑和替换用例的复跑命令

在基线和固定 GPUI 子模块都就绪的独立检出目录中接入探针。以下命令从本仓库根运行，`audit_checkout` 指向一份尚未接入这些探针的隔离副本。两个 Rust 文件只注册为测试模块。

```sh
cp docs/audit/evidence/persistence-tests.rs "$audit_checkout/src/editor/tests/persist_audit.rs"
cp docs/audit/evidence/document-replace.rs "$audit_checkout/src/editor/workspace/tests/document_replace_audit.rs"
printf '\nmod persist_audit;\n' >> "$audit_checkout/src/editor/tests.rs"
printf '\nmod document_replace_audit;\n' >> "$audit_checkout/src/editor/workspace/tests.rs"
patch -d "$audit_checkout" -p1 -i "$PWD/docs/audit/evidence/projection-redo-regional.patch"
patch -d "$audit_checkout" -p1 -i "$PWD/docs/audit/evidence/projection-find-rendered-tail.patch"
cargo test --manifest-path "$audit_checkout/Cargo.toml" --locked --bin velora audit_persist_ -- --nocapture --test-threads=1
cargo test --manifest-path "$audit_checkout/Cargo.toml" --locked --bin velora audit_projection_ -- --nocapture --test-threads=1
cargo test --manifest-path "$audit_checkout/Cargo.toml" --locked --bin velora audit_replace_ -- --nocapture --test-threads=1
cargo test --manifest-path "$audit_checkout/Cargo.toml" --locked --release --bin velora audit_replace_bench_dense_replace -- --ignored --nocapture --test-threads=1
```

缺陷用例断言修复后的期望，所以基线应在上述具体断言处失败。先检查对照是否成功，再核对失败位置。运行原生恢复实验可用 `python3 -B scripts/audit/macos_recovery.py target/release/velora --output target/recovery-controls.json`。探针在绑定案例覆盖合成外部正文时返回 1。

## 复跑日常打开、编辑与渲染

原生打开使用本机应用 Release。每次调用选用新的输出文件。在独立检出中加原生补丁并重新构建，两个开关由脚本在各个新进程中设置。命令从仓库根目录执行，`$native_checkout` 指向该独立检出，`$native_executable` 指向带开关的 Release 应用。原型仅用于实验。

```sh
python3 -B docs/audit/evidence/daily-open-macos.py target/release/velora --output target/daily-file.json
python3 -B docs/audit/evidence/daily-open-macos.py target/release/velora --route workspace-session --rss-limit-mib 768 --timeout 3 --output target/daily-session.json
patch -d "$native_checkout" -p1 -i "$PWD/docs/audit/evidence/daily-open-native.patch"
cargo build --manifest-path "$native_checkout/Cargo.toml" --release --locked
python3 -B docs/audit/evidence/daily-open-macos.py "$native_executable" --ab --repeat 5 --rss-limit-mib 768 --timeout 5 --output target/daily-open-paired.json
```

编辑与绘制另用一份只接入以下探针的基线检出，`$audit_checkout` 含 GPUI 子模块。先接入补丁，再注册普通编辑会话的模块。`cargo test --no-run` 的末行给出当前构建的测试可执行文件，将其完整路径赋给 `$audit_test_binary`。等原生采样与编译结束后执行串行脚本。每个子进程限制 240 秒和 2 GiB RSS，记录日志、二进制 SHA-256、CPU 和峰值 RSS。正式样本使用 Release，调试构建仅用于检查断言。

```sh
patch -d "$audit_checkout" -p1 -i "$PWD/docs/audit/evidence/daily-edit-index-experiment.patch"
patch -d "$audit_checkout" -p1 -i "$PWD/docs/audit/evidence/daily-render-focus-ab.patch"
patch -d "$audit_checkout" -p1 -i "$PWD/docs/audit/evidence/daily-edit-footnote-experiment.patch"
cp docs/audit/evidence/daily-text-session.rs "$audit_checkout/src/editor/tests/daily_text_session.rs"
printf '\nmod daily_text_session;\n' >> "$audit_checkout/src/editor/tests.rs"
cargo test --manifest-path "$audit_checkout/Cargo.toml" --release --locked --bin velora --no-run
python3 -B docs/audit/evidence/daily-text-run.py "$audit_test_binary" target/daily-text-rerun
python3 -B docs/audit/evidence/daily-text-run.py "$audit_test_binary" target/daily-footnote-rerun --footnote-only
python3 -B docs/audit/evidence/daily-text-run.py "$audit_test_binary" target/daily-txt-rerun --txt-typing-only
```

编辑会话通过当前窗口的输入处理器插入已提交字符，逐键校验内容。正文绘制使用 Apple CoreText，统计至 CPU 生成场景完成。TXT 点编辑对照采用仓库已有的 Noop 测试窗口。三个边界各自解释，原生候选窗、GPU 呈现和显示刷新周期另需平台跟踪。[基准报告](03-benchmark-report.md)


已开工作区的分批打开原型使用独立的基线检出。下列命令中的 `$workspace_checkout` 指向含固定 GPUI 子模块的干净目录。测试先打开一个已有标签，再通过应用的正常工作区入口打开新文件。每档在基线和候选之间交替，检查源内容、首帧已挂载、自然排空后的所有根区间、尾段定位及未排空时编辑首段。输出同时给出打开返回、第一遍正文绘制、完全排空三个时间。

```sh
patch -d "$workspace_checkout" -p1 -i "$PWD/docs/audit/evidence/daily-workspace-open-ab.patch"
cargo test --manifest-path "$workspace_checkout/Cargo.toml" --release --locked --bin velora audit_daily_new_workspace_open_ab -- --ignored --nocapture --test-threads=1
```
