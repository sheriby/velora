# Velora 工程审计 · 2026-12-03

审计对象为 Velora 0.4.1 的 `c4d541a6ab890036f8b9ede221b20c9876965cad`（`main`）。固定 GPUI 子模块为 `2e75b3bab5c8663a718c89ccad5c3ad04d417547`。审计产物包含专项报告、原始采样、问题清单、路线图及隔离实验，应用工程源码和锁文件未改动。

修复工作从[统一问题清单](14-issue-registry.md)和[路线图](15-optimization-roadmap.md)进入。日常打开、输入和绘制的实测见[性能审计](01-performance-audit.md)与[基准报告](03-benchmark-report.md)。

优化分支的[独立验收与实测](../reviews/acceptance-f89021dd/README.md)及 [v0.4.2 修复复验](../reviews/acceptance-f89021dd/v0.4.2复验.md)可与下列原始结论对照。

## 报告入口

| 文档 | 范围 |
| --- | --- |
| [00 综合审计](00-executive-summary.md) | 风险、实测、优先级与总体判断 |
| [01 性能](01-performance-audit.md) | 打开 TXT／Markdown、普通按键写回、正文重绘与滚动、上下文功能开销 |
| [02 GPUI](02-gpui-audit.md) | 固定框架的帧、布局、实体、任务和 GPU |
| [03 基准](03-benchmark-report.md) | 原生进程首窗、工作区开页、连续输入与滚动帧的实测，以及 10 KiB 至 100 MiB 规模曲线 |
| [04 Markdown](04-markdown-correctness.md) | 规范、导入投影与导出对照 |
| [05 资源](05-memory-and-resource-audit.md) | 标签、任务、缓存与媒体生命周期 |
| [06 Mermaid](06-mermaid-audit.md) | 图表语料、布局、缓存及主题 |
| [07 Rust 架构](07-architecture-audit.md) | 所有权、模块边界、时序与安全约定 |
| [08 UI 与交互](08-ui-ux-audit.md) | 视图、状态、焦点、键盘和可访问性 |
| [09 IME 与 Unicode](09-ime-and-unicode-audit.md) | 原生事件桥、文本坐标与撤销 |
| [10 数据安全](10-data-safety-audit.md) | 恢复、保存、编码和外部改写 |
| [11 跨平台](11-cross-platform-audit.md) | macOS、Windows 与 Linux 范围 |
| [12 依赖与构建](12-dependency-and-build-audit.md) | 锁定图、已知公告和发布 |
| [13 可靠性](13-testing-and-reliability.md) | 单测、属性语料、CI 和覆盖缺口 |
| [14 统一问题清单](14-issue-registry.md) | 编号、证据、方案及验收 |
| [15 优化路线图](15-optimization-roadmap.md) | 前置、独立工程任务和风险 |
| [16 最终验证](16-validation-report.md) | 已跑命令、边界、复现和交叉审核 |
| [17-performance-best-practices.md](17-performance-best-practices.md) | 通用原则与 Velora 特定约定 |
| [17-remediation-plan.md](17-remediation-plan.md) | 修复计划 |
| [18-remediation-report.md](18-remediation-report.md) | 逐项修复报告 |
| [19-performance-comparison.md](19-performance-comparison.md) | 打开、编辑与渲染的性能对照 |
| [20-regression-report.md](20-regression-report.md) | 回归验证 |
| [21-remaining-issues.md](21-remaining-issues.md) | 剩余问题 |

## 可复用材料

- [测量原始记录](measurements) 包含逐子进程时间、样本、RSS、构建配置标识和终止原因，NDJSON 为每行一个 JSON 对象。
- [复现材料](evidence) 含日常打开、输入和滚动的隔离实验，以及 Markdown 最小语料、保存用例、UTF-16 等对照。仅把测试接入临时副本执行。
- [核心基准](../../tools/audit/benchmark.py)、[Mac 窗口探针](../../scripts/audit/macos_gui.py)、[OSV 扫描](../../tools/audit/scan_lockfile.py) 以仓库已构建的版本与固定样本复跑。
- [Mermaid 图表语料](../../fixtures/audit/mermaid) 覆盖流程图、时序图、状态图及异常输入。

编号来自统一清单，状态由具体证据界定。测试复现说明失败的可观察结果，源码确认说明调用链，待实机说明平台或输入条件尚未观察。
