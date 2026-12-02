# Apple Blocks ABI 兼容补丁

来源为 Steven Sheldon 的 rust-block 0.1.6（上游标签 47178790cfc9d4a8b092051d8b413b78bd31254a），依 MIT 许可使用，保留原库及 C 互操作测试。锁定此副本是为了解除稳定 Rust 对外部无居留静态对象的诊断。系统符号只取原始地址，所有原有 C 调用约定显式写作 `extern "C"`。上游测试辅助库改用同一项目的现行编译器封装 cc。

应用及第三方的 Blocks API 保持相同。[上游仓库](https://github.com/SSheldon/rust-block)
