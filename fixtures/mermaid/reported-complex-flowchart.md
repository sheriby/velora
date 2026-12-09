```mermaid
flowchart TD
    U["用户/评测 harness"] --> S["dsh 会话"]
    S --> MAIN["主模型: 强 agent 模型<br/>(deepseek-v4.1 等, agentic 强)"]
    MAIN -->|"文本/表格/代码任务"| MAIN
    MAIN -->|"工作区里有图"| RI["read_image<br/>(主模型声明 image input 时)"]
    MAIN -->|"工作区里有视频"| AV["analyze_video (MCP)<br/>→ vllm Qwen3-VL"]
    RI --> ATT["attachment 管线<br/>(image_url 自动拼装)"]
    AV --> TXT["带时间戳的文本结论"]
    ATT --> MAIN
    TXT --> MAIN
    MAIN --> ANS["回答: 先视频取口径 → 表格计算 → 答案"]
```
