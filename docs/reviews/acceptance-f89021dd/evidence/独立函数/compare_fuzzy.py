"""用原验收的基线、输入和计时顺序复跑当前检出版本的模糊搜索。"""

from pathlib import Path
import subprocess
import tempfile


directory = Path(__file__).resolve().parent
repository = Path(subprocess.check_output(
    ["git", "-C", str(directory), "rev-parse", "--show-toplevel"], text=True).strip())
fixture = (directory / "fuzzy.rs").read_text(encoding="utf-8")
backend = (repository / "src/editor/workspace/search_backend.rs").read_text(encoding="utf-8")
functions = backend[backend.index("pub(crate) fn fuzzy_subsequence_ranges"):backend.index("/// 工作区搜索的待扫文件")]
probe = (fixture[:fixture.index("mod head")] + "mod head { use std::ops::Range;\n" +
         functions + "}\n" + fixture[fixture.index("fn measure"):])
with tempfile.TemporaryDirectory() as temp:
    source = Path(temp) / "probe.rs"
    binary = Path(temp) / "probe"
    source.write_text(probe, encoding="utf-8")
    subprocess.run(["rustc", "--edition=2024", "-O", str(source), "-o", str(binary)], check=True)
    subprocess.run([str(binary)], check=True)
