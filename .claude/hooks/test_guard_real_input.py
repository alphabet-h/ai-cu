"""guard_real_input.py のテスト。実行: python .claude/hooks/test_guard_real_input.py"""

import base64
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.dont_write_bytecode = True  # __pycache__ を作らない (git に混ざるのを防ぐ)

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)

import guard_real_input as g  # noqa: E402


def event(cmd, tool="Bash"):
    return {"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": {"command": cmd}}


# 速さのテストの判定 (D-205)。壁時計の絶対の秒は、機械の負荷と読みの追加 (定数倍) で落ちるので使わない。
# 同じ形を n 回と n/10 回で繰り返した入力の CPU 時間の比を見る (線形で約 10、二乗で約 100)。
LINEAR_RATIO = 40.0  # 比の上限
SMALL_FLOOR = 0.05  # 分母の下限 (秒)。Windows の process_time の刻みは約 15.6 ms。小さい方はこれを十分に超える n にする
# n の目安: 静かなときに大きい方が約 2 秒までになる n にする (混むと CPU 時間も数倍に延びる。D-261)。小さい方は 0.075 秒以上 (D-205)
CPU_CEILING = 20.0  # 大きい方の CPU 時間の上限 (秒)。全体が一様に遅くなる退行を捕まえる


def assert_scales_linearly(tc, run, n, clock=time.process_time):
    """run(k) を k = n // 10 で 3 回 (最小を取る)、k = n で 1 回測り、上限と比を確かめる。大きい方の run の戻り値を返す。"""
    small = []
    for _ in range(3):
        t0 = clock()
        run(max(1, n // 10))
        small.append(clock() - t0)
    t0 = clock()
    result = run(n)
    big = clock() - t0
    ratio = big / max(min(small), SMALL_FLOOR)
    detail = "n=%d small=%s big=%.3f ratio=%.1f" % (n, ["%.3f" % s for s in small], big, ratio)
    tc.assertLess(big, CPU_CEILING, "ceiling: " + detail)
    tc.assertLess(ratio, LINEAR_RATIO, "ratio: " + detail)
    return result


class Denied(unittest.TestCase):
    CASES = [
        # 素直な起動
        "ai-cu run actions.json",
        "ai-cu click 10 20",
        "ai-cu drag 1 2 3 4",
        "target/debug/ai-cu run a.json",
        r"target\debug\ai-cu.exe run a.json",
        "RUST_LOG=debug ai-cu run a.json",
        # release ビルドでも、設定を書き換える config の下位コマンドと、起動先の分からない形は止める (D-051)
        "target/release/ai-cu.exe config set allow.keys x",
        "release/ai-cu.exe run a.json",
        "target/release/tools/ai-cu.exe run a.json",
        "target/release-fast/ai-cu.exe run a.json",
        "cargo run --release -- run a.json",
        "cargo run --release -- shot --out x.png --region 0,0,10,10 && target/debug/ai-cu.exe run a.json",
        "cd /tmp && ai-cu run a.json",
        "echo hi; ai-cu key ctrl+s",
        "ai-cu somethingnew",  # 未知のサブコマンドは fail-safe で止める
        "ai-cu --config x.toml run a.json",  # 値付きオプションを前置しても、実入力は止める
        "ai-cu -v hotkey ctrl+c",
        # `--config` の次の語は、読み取りの語でも設定のパスの値 (clap と同じ読み。D-164)
        "ai-cu --config shot click 1,2",
        "ai-cu --config pixel click 1,2",
        "ai-cu --config tree run a.json",
        "cargo run -- --config shot click 1,2",
        "& $exe --config shot click 1,2",
        "ai-cu --config validate config set allow.keys x",
        "ai-cu config --config show set allow.keys x",
        'ai-cu --config "" click 1,2',  # 空の値も 1 語 (直す前から止まる。退行の番人)
        # MCP サーバーは常駐して実入力を送る (D-055)。debug と cargo run からは止める
        "ai-cu mcp",
        "cargo run -- mcp",
        "target/debug/ai-cu.exe mcp",
        "ai-cu --config t.toml mcp",
        "ai-cu focus notepad.exe",
        # resize は窓の大きさを変える (D-150)。起動先を変数で渡す形は ACTIONS の語だけで見るので、ACTIONS に要る
        "ai-cu resize notepad.exe --width 800 --height 600",
        "& $exe resize notepad.exe --width 800 --height 600",
        "python tools/client.py $cu resize notepad.exe --width 1 --height 1",
        # clipboard は利用者のクリップボードを書き換える (D-157)。resize と同じく、変数の形は ACTIONS に要る
        "ai-cu clipboard hello",
        "& $exe clipboard -",
        "python tools/client.py $cu clipboard x",
        # minimize は窓を最小化する (D-182)。resize と同じく、変数の形は ACTIONS に要る
        "ai-cu minimize notepad.exe",
        "& $exe minimize notepad.exe",
        "python tools/client.py $cu minimize notepad.exe",
        # restore は最小化の窓を戻す (D-182)。minimize と同じく、変数の形は ACTIONS に要る
        "ai-cu restore notepad.exe",
        "& $exe restore notepad.exe",
        "python tools/client.py $cu restore notepad.exe",
        # pixel は読み取り (D-162) だが、同じ行の実入力は止める
        "ai-cu pixel 1,2; ai-cu click 1,2",
        # python の客 (docs/manual-check/mcp_client.py) の引数に ai-cu があれば、その起動として見る
        "python docs/manual-check/mcp_client.py target/debug/ai-cu.exe mcp -- docs/manual-check/mcp-requests.jsonl",
        "python docs/manual-check/mcp_client.py ai-cu mcp -- x.jsonl",
        "python -I docs/manual-check/mcp_client.py target/debug/ai-cu.exe mcp -- x.jsonl --timeout 30",
        "py -3 docs/manual-check/mcp_client.py target/debug/ai-cu.exe mcp -- x.jsonl",
        "python docs/manual-check/mcp_client.py $cu mcp -- x.jsonl",  # 起動先が分からない
        # cargo run (グローバルオプション、-- の省略、パッケージ指定)
        "cargo run -- run a.json",
        "cargo run --release -- click 1 2",
        "cargo +nightly run -- type hello",
        "cargo -q run -- run a.json",
        "cargo --quiet run -- run a.json",
        "cargo --locked run -- click 1 2",
        "cargo --color never run -- run a.json",
        "cargo -q r -- click 1 2",
        "cargo run --release click 10 20",  # `--` が無くても cargo は引数を渡す
        "cargo run -p ai-cu run a.json",
        "cargo run --bin ai-cu click 1 2",
        "cargo run --manifest-path Cargo.toml --bin ai-cu -- run a.json",
        # 先頭の語ではない起動
        "out=$(ai-cu run a.json)",
        "echo $(ai-cu click 1 2)",
        "echo `ai-cu run a.json`",
        "$r = ai-cu run a.json | ConvertFrom-Json",
        r"$out = .\target\debug\ai-cu.exe run a.json",
        "time ai-cu run a.json",
        "timeout 5 ai-cu run a.json",
        "timeout -s KILL 5 ai-cu run a.json",
        "env FOO=1 ai-cu run a.json",
        "nohup ai-cu run a.json",
        "echo a.json | xargs ai-cu run",
        "echo a.json | xargs -a list.txt ai-cu run",
        "(ai-cu run a.json)",
        "{ ai-cu run a.json; }",
        "for f in a b; do ai-cu run $f.json; done",
        "if true; then ai-cu click 1 2; fi",
        "Get-ChildItem *.json | ForEach-Object { ai-cu run $_ }",
        "git -C D:/x status && ai-cu run a.json",
        '& (Join-Path target ai-cu.exe) run a.json',
        '& $exe run a.json',
        # シェルや包みの中
        "bash -c 'target/debug/ai-cu run a.json'",
        "bash -lc \"cargo run -- run a.json\"",
        'cmd /c "target\\debug\\ai-cu.exe run a.json"',
        'powershell -NoProfile -Command "ai-cu run a.json"',
        'Start-Process "target\\debug\\ai-cu.exe" -ArgumentList "run a.json"',
        # config: 設定を書き換える下位コマンドは止める
        "ai-cu config set allow.keys x",
        "ai-cu config init",
        "ai-cu config edit",
    ]

    def test_denied(self):
        for cmd in self.CASES:
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd), cmd)
                self.assertIsNotNone(g.decide(event(cmd)))

    def test_every_covered_tool_is_denied(self):
        for tool in ("Bash", "PowerShell", "Monitor"):
            with self.subTest(tool=tool):
                self.assertIsNotNone(g.decide(event("ai-cu run a.json", tool=tool)))


class Allowed(unittest.TestCase):
    CASES = [
        # ビルドと検索
        "cargo test",
        "cargo test -- --ignored",
        "cargo test -p ai-cu",
        "cargo build --release",
        "cargo build -p ai-cu",
        "cargo clippy --all-targets -- -D warnings",
        'rg "ai-cu run" docs',
        'rg "shot|ai-cu run" docs',
        "echo ai-cu run a.json",
        "ls target/debug/ai-cu.exe",
        'Select-String ai-cu README.md',
        'bash -lc "rg ai-cu src"',
        'sh -c "cargo build -p ai-cu"',
        'powershell -Command "Select-String ai-cu README.md"',
        r"cmd /c dir target\debug\ai-cu.exe",
        "git -C C:/src/ai-cu status",
        "python .claude/hooks/test_guard_real_input.py",
        "python docs/manual-check/mcp_client.py",
        "python docs/manual-check/mcp_client.py target/release/ai-cu.exe guide -- x.jsonl",
        "python docs/manual-check/mcp_client.py target/release/ai-cu.exe --help",
        "python scripts/report.py --out target/ai-cu-report.txt",
        "bash scripts/build.sh",
        "",
        # 別のバイナリ (フィクスチャウィンドウなど)
        "cargo run --example fixture -- --size 400x300",
        "cargo run --bin other -- gen",
        "cargo run -p xtask -- build",
        "cargo run -p fixture -- --size 400x300",
        # 引数なし、help、version、dry-run
        "cargo run",
        "ai-cu",
        "ai-cu --help",
        "ai-cu --version",
        "ai-cu -V",
        "ai-cu run --help",
        "ai-cu run actions.json --dry-run",
        "cargo run -- --help",
        # 読み取り専用のサブコマンド (設定のパスを前置してもよい)
        "ai-cu shot out.png",
        "ai-cu validate actions.json",
        "ai-cu schema",
        "ai-cu check actions.json",
        "ai-cu doctor",
        "ai-cu list",
        "ai-cu windows",
        "ai-cu guide",
        "target/release/ai-cu.exe guide",
        # find と text は UI Automation で読むだけ (D-054 の追記)
        "ai-cu find --window notepad.exe --type button",
        "cargo run -- text --window notepad.exe --type document",
        "target/debug/ai-cu find --window notepad.exe --name 保存",
        # wait-for は find / text と同じく UI Automation で読むだけで、入力を送らない (D-068 の追記)
        "ai-cu wait-for notepad.exe --name 保存",
        "cargo run -- wait-for notepad.exe --text 一手ずつ --type document --timeout-ms 3000",
        "target/debug/ai-cu wait-for notepad.exe --title zzz --absent --timeout-ms 1000",
        # tree は find と同じく UI Automation で読むだけ (D-084)
        "ai-cu tree --window notepad.exe",
        "cargo run -- tree --window notepad.exe --depth 3",
        "target/debug/ai-cu tree --window notepad.exe --all",
        # pixel は点ごとの 1x1 を撮って色を読むだけで、入力を送らない (D-146、D-162)
        "ai-cu pixel 100,200",
        "cargo run -- pixel 100,200 300,400",
        "target/debug/ai-cu pixel --config=target/t.toml -5,7",
        "ai-cu explain actions.json",
        "ai-cu completions powershell",
        "target/debug/ai-cu validate a.json",
        "ai-cu --config t.toml validate x.json",
        "ai-cu -c t.toml validate x.json",
        "ai-cu --config target/t.toml schema",
        "ai-cu --config=target/t.toml validate x.json",
        # `--config` の値が読み取りの語と同じ字でも、正当な起動は通る (D-164)
        "ai-cu --config shot",
        "ai-cu --config shot shot --out x.png --region 0,0,10,10",
        "ai-cu validate --config t.toml x.json",
        "AI_CU_CONFIG=target/t.toml ai-cu validate x.json",
        "cargo run -- --config target/t.toml validate a.json",
        "cargo run -- shot out.png",
        "ai-cu config",
        "ai-cu config show",
        "ai-cu config path",
        "ai-cu config get allow.keys",
        "ai-cu --config target/t.toml config show",
        "target/release/ai-cu.exe config show",
        "target/release/ai-cu.exe run a.json --dry-run",
        # 読み取り専用は release のパスでも opt-in に関係なく通る
        "./target/release/ai-cu.exe shot --out target/x.png --region 0,0,800,600",
        "out=$(target/release/ai-cu.exe windows)",
        "target/release/ai-cu.exe pixel 100,200",
    ]

    def test_allowed(self):
        for cmd in self.CASES:
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}), cmd)
                self.assertIsNone(g.decide(event(cmd), environ={}))


def _touch(path):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8"):
        pass


class PathsNamedAiCu(unittest.TestCase):
    """1 段のコマンドで、python の引数の ai-cu という名前のフォルダの絶対パスは起動と見ない (D-165)。
    隣に起動できるファイルがある、実在しない、相対、前の段がある繋ぎ (cd … &&、cp …;)、シェルの中、の形は今までどおり止める。
    先頭の段の広げ方は LeadingSegment (D-192)。Bash の、読むだけのコマンドでの広げ方は PlainCommands (D-269)。"""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d165-")
        t = cls.tmp.replace("\\", "/")
        cls.base, cls.side, cls.sidecmd, cls.sideps = (t + "/base", t + "/side", t + "/sidecmd", t + "/sideps")
        for d in (cls.base, cls.side, cls.sidecmd, cls.sideps):
            os.makedirs(d + "/ai-cu")
        _touch(cls.side + "/ai-cu.exe")
        _touch(cls.sidecmd + "/ai-cu.cmd")
        _touch(cls.sideps + "/ai-cu.ps1")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def allowed(self):
        b = self.base
        return [
            f"python -B probe.py {b}/ai-cu {b}/ai-cu/target/debug/ai-cu.exe",
            f"python -B probe.py {b}/ai-cu debug",
            f'python probe.py "{b}/ai-cu" debug',
            f"python probe.py {b}/ai-cu debug > out.log 2>&1",
            f'python probe.py "{b.replace("/", chr(92))}\\ai-cu" debug',  # 引用符に囲んだ逆スラッシュ
        ]

    def denied(self):
        b = self.base
        return [
            f"python probe.py {self.side}/ai-cu mcp",  # 隣に ai-cu.exe
            f"python probe.py {self.sidecmd}/ai-cu mcp",
            f"python probe.py {self.sideps}/ai-cu mcp",
            f"python probe.py {b}/no-such/ai-cu mcp",  # 実在しない
            f"python probe.py {b}/ai-cu target/debug/ai-cu.exe mcp -- x",  # フォルダの次の本物の起動
            f"{b}/ai-cu run a.json",  # 頭には当てない
            "python probe.py ./ai-cu mcp",  # 相対
            "python probe.py ai-cu mcp",  # 素の名前
            f"cd {b} && python probe.py {b}/ai-cu mcp",  # 繋ぎがある
            f"cp x y; python probe.py {b}/ai-cu mcp",
            f'bash -c "python probe.py {b}/ai-cu mcp"',  # シェルの中
            f"python probe.py {b.replace('/', chr(92))}\\ai-cu mcp",  # Bash で引用符の無い逆スラッシュは消える
            f"python probe.py {b}/ai-cu mcp > {b}/ai-cu.cmd",  # リダイレクトが隣を作る
        ]

    def test_allowed(self):
        for cmd in self.allowed():
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}), cmd)
                self.assertIsNone(g.decide(event(cmd), environ={}))

    def test_denied(self):
        for cmd in self.denied():
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}), cmd)

    def test_backslash_unquoted_allowed_in_powershell(self):
        cmd = f"python probe.py {self.base.replace('/', chr(92))}\\ai-cu debug"
        self.assertIsNone(g.decide(event(cmd, tool="PowerShell"), environ={}))

    def test_git_bash_drive_form(self):
        m = re.match(r"^([A-Za-z]):(/.*)$", self.base)
        if not m:
            self.skipTest("一時の場所がドライブの形でない")
        gb = "/" + m.group(1).lower() + m.group(2)
        cmd = f"python probe.py {gb}/ai-cu debug"
        self.assertIsNone(g.decide(event(cmd), environ={}), cmd)
        # PowerShell では /d/x は今のドライブの \d\x なので直さない
        self.assertIsNotNone(g.decide(event(cmd.replace(" debug", " mcp"), tool="PowerShell"), environ={}))

    def test_fixed_exts_without_pathext(self):
        with mock.patch.dict(os.environ, {"PATHEXT": ""}):
            for d in (self.sidecmd, self.sideps):
                cmd = f"python probe.py {d}/ai-cu mcp"
                with self.subTest(cmd=cmd):
                    self.assertTrue(g.violation(cmd, environ={}), cmd)


class LeadingSegment(unittest.TestCase):
    """先頭の段の python の引数の、ai-cu という名前のフォルダの絶対パスは、後ろの繋ぎが ; && || 改行なら起動と見ない (D-192)。
    パイプ・単独の &・置き換え・前の段・代入でない前置き・閉じていない引用符の形は止める (Bash の、読むだけのコマンドの
    パイプと前の段は通す。PlainCommands。D-269)。"""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d192-")
        t = cls.tmp.replace("\\", "/")
        cls.base, cls.side = t + "/base", t + "/side"
        for d in (cls.base, cls.side):
            os.makedirs(d + "/ai-cu")
        _touch(cls.side + "/ai-cu.exe")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def allowed(self):
        b = self.base
        return [
            f"python probe.py {b}/ai-cu rescale out.log; grep x out.log; git -C {b}/ai-cu diff --stat",
            f"python probe.py {b}/ai-cu rescale && echo ok",
            f"python probe.py {b}/ai-cu rescale || echo ng",
            f"python probe.py {b}/ai-cu rescale\ngrep x out.log",
            f"python probe.py {b}/ai-cu rescale > out.log 2>&1; tail -n 5 out.log",
            f'python probe.py "{b}/ai-cu" rescale; echo done',
            f"AI_CU_X=1 python probe.py {b}/ai-cu rescale; echo x",  # 代入の前置き
            f"python probe.py {b}/ai-cu rescale && echo ok | tail -n 1",  # && の後ろのパイプは python の後に走る
        ]

    def denied(self):
        b = self.base
        return [
            f"python probe.py {b}/ai-cu mcp | tail -n 5",  # パイプ
            f"python probe.py {b}/ai-cu mcp & echo bg",  # 裏で走らせる
            f"python probe.py {b}/ai-cu mcp |& tail",
            f"python probe.py {b}/ai-cu mcp &> out.log; echo x",
            f"python probe.py {b}/ai-cu mcp $(cp x {b}/ai-cu.exe); echo x",  # 置き換え
            f"python probe.py {b}/ai-cu mcp `cp x {b}/ai-cu.exe`; echo x",
            f"python probe.py {b}/ai-cu mcp\recho x",  # 単独の CR
            f"python probe.py {b}/ai-cu mcp > {b}/ai-cu.cmd; echo x",  # 隣を作るリダイレクト
            f"echo a; python probe.py {b}/ai-cu mcp",  # 2 段目
            f"python probe.py {b}/ai-cu rescale; python probe.py {b}/ai-cu mcp",  # 2 段目の python
            f"python probe.py {b}/ai-cu rescale; target/debug/ai-cu.exe run a.json",  # 後ろの本物の起動
            f"(python probe.py {b}/ai-cu mcp); echo x",  # かっこ
            f"{{ python probe.py {b}/ai-cu mcp; }}; echo x",  # 波かっこ
            f"python probe.py {self.side}/ai-cu mcp; echo x",  # 隣に exe
            f'bash -c "python probe.py {b}/ai-cu mcp; echo x"',  # シェルの中
            "python probe.py ./ai-cu mcp; echo x",  # 相対
            f"while ! python probe.py {b}/ai-cu mcp; do echo x; done",  # ループ
            f"start python probe.py {b}/ai-cu mcp; echo x",  # 待たない起動
            f"time python probe.py {b}/ai-cu mcp; echo x",  # 代入でない前置き
            f'python probe.py {b}/ai-cu mcp; echo "x',  # 閉じていない引用符
            f'python probe.py {b}/ai-cu mcp "',  # 閉じていない引用符の 1 段 (D-165 から厳しくなる側)
            f"python probe.py {b}/ai-cu mcp <(cp x {b}/ai-cu.exe); echo x",  # プロセス置換
            f"python probe.py {b}/ai-cu mcp }} ; echo x",
            "python probe.py 2>&1 target/debug/ai-cu.exe run a.json",  # 2>&1 の & で段を切らない
            "target/debug/ai-cu.exe 2>&1 run a.json",
            f"python probe.py {b}/ai-cu mcp && echo ok & cp x {b}/ai-cu.exe",  # && は & より強く結び付く
            f"python probe.py {b}/ai-cu mcp || echo ng & cp x {b}/ai-cu.exe",
            f"python probe.py {b}/ai-cu mcp |(cp x {b}/ai-cu.exe); echo x",  # パイプの先がサブシェル
            f"python probe.py {b}/ai-cu mcp |\ncp x {b}/ai-cu.exe",  # 改行をまたぐパイプ
            f"python probe.py {b}/ai-cu mcp <<EOF\n$(cp x {b}/ai-cu.exe)\nEOF",  # ヒアドキュメントの本文の置き換え
            f"python probe.py {b}/ai-cu mcp <<EOF\n`cp x {b}/ai-cu.exe`\nEOF",
            f"python probe.py {b}/ai-cu mcp `\ncp -t {b} target/debug/ai-cu.exe\n`; echo x",  # ` + 改行の置き換え
        ]

    def test_allowed(self):
        for cmd in self.allowed():
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}), cmd)
                self.assertIsNone(g.decide(event(cmd), environ={}))

    def test_allowed_powershell(self):
        cmd = f"python probe.py {self.base}/ai-cu rescale; Get-Content out.log"
        self.assertFalse(g.violation(cmd, environ={}, tool="PowerShell"), cmd)
        self.assertIsNone(g.decide(event(cmd, tool="PowerShell"), environ={}))

    def test_denied(self):
        for cmd in self.denied():
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}), cmd)

    def test_fd_dup_is_a_redirect(self):
        # 2>&1 を取り除いてから段を分けるので、2> を未知のサブコマンドと読んで偶然止めていた形が通る (D-192)
        for cmd in ("ai-cu 2>&1 shot", "ai-cu run 2>&1 --dry-run", "cargo run 2>&1 -- shot"):
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}), cmd)


class EscapesAndContinuations(unittest.TestCase):
    """エスケープした引用符と $' は、引用符の開閉を決められない形として素朴に分ける (D-193)。"""

    T = "target/debug/ai-cu.exe run a.json"

    def denied(self):
        t = self.T
        return [
            ("Bash", 'echo \\"; ' + t + '; echo \\"'),
            ("Bash", "echo \\'; " + t + "; echo \\'"),
            ("PowerShell", 'echo `"; ' + t + '; echo `"'),
            ("Bash", 'echo "a\\"" ; ' + t + ' ; echo "\\""'),  # 外の規則でも止まる
            ("Bash", "echo $'\\''; " + t + "; echo $'\\''"),
            ("Bash", 'echo "\\"" ; ' + t + ' ; echo \\"'),  # 二重引用符の中の規則だけが止める形
            ("Bash", "echo $'\\''; " + t + "\necho '"),  # 片側だけの $'\'' (ANSI-C の引用)
            ("Bash", 'ai-cu run "a\\"b"'),
            # PowerShell は ‘ ’ ‚ ‛ “ ” „ も引用符として読む。中の ' で対がずれる
            ("PowerShell", "echo “'” ; " + t + " ; echo “'”"),
            ("PowerShell", "echo ‘\"’ ; " + t + " ; echo ‘\"’"),
        ]

    def allowed(self):
        return [
            ("Bash", 'grep "a\\"b" f; echo ok'),
            ("Bash", 'echo \\"hi\\"'),
        ]

    def denied_continuations(self):
        """行の継続は道具ごとに、そのシェルが消す場所でだけ消す (D-193)。"""
        t = self.T
        return [
            ("PowerShell", "echo x \\\n" + t),  # PowerShell の \ + 改行は文の切れ目
            ("Bash", "echo x `\n" + t + "\n`"),  # bash のバッククォートは置き換えの開き
            ("Bash", "powershell -Command 'echo x \\\n" + t + "'"),  # 単引用符の中は外では消さない
            ("PowerShell", "bash -c 'echo x `\n" + t + "\n`'"),
            ("Bash", "target/debug/ai-cu.exe\\\n  run a.json"),  # 前に空白の無い継続
            ("Monitor", "target/debug/ai-cu.exe\\\n  run a.json"),
            ("PowerShell", "target/debug/ai-cu.exe `\nrun a.json"),  # 消さないと引数なしの段に分かれる
            ("Bash", "cargo \\\nrun -- click 1,2"),  # 消さないと `cargo \` と頭が run の段に分かれる
            ("Monitor", "cargo \\\nrun -- click 1,2"),
            ("Bash", 'powershell -Command "target/debug/ai-cu.exe\\\n run a.json"'),  # bash は二重引用符の中も消す
            ("Bash", "echo a\\\\\n" + t),  # 偶数の \ の後の改行は文の切れ目
            ("Monitor", "echo a\\\\\n" + t),
            ("Bash", 'powershell -Command "x\\\\\n' + t + '"'),
            ("PowerShell", "echo a``\n" + t),  # 偶数のバッククォート
            ("PowerShell", "target/debug/ai-cu.exe `\r\nrun a.json"),  # CR LF の継続
            ("Bash", "cargo \\\r\nrun -- click 1,2"),
            ("Bash", "echo \\'; powershell -Command 'x \\\n" + t + "'"),  # 決められない形: 消さない側で止まる
            ("PowerShell", 'echo `"; target/debug/ai-cu.exe `\nrun a.json'),  # 決められない形: 消した側で止まる
            ("Bash", "powershell -Command 'target/debug/ai-cu.exe `\nrun a.json'"),  # 入れ子は PowerShell として読む
            # コメントの中の \ / バッククォートは継続にならない: 消した文字列と消さない文字列の両方を読む
            ("Bash", "echo a # x \\\n" + t),
            ("Bash", "echo a # x\\\n" + t),
            ("PowerShell", "echo a # x `\n" + t),
            ("Bash", "echo x \\\r\n" + t),  # bash の \ + CR は CR のエスケープで、改行は文の切れ目
        ]

    def denied_cut_args(self):
        """決められない形は、素朴な分け方と近似の走査 (エスケープを普通の字と読む) の両方で読む。
        素朴な分け方だけだと、引用した値 (--config "a;b.toml") の中の区切りで ai-cu の引数が切れて通る (D-193)。"""
        return [
            ("Bash", 'target/debug/ai-cu.exe --config "D:/cfg (old)/c.toml" click 1 1; echo \\"done\\"'),
            ("Bash", 'echo "say \\"hi\\""; target/debug/ai-cu.exe --config "a;b.toml" click 1 1'),
            ("PowerShell", 'Write-Host "say `"hi`""; target/debug/ai-cu.exe --config "D:/x (1)/c.toml" click 1 1'),
            ("Bash", 'cargo run --manifest-path "D:/x (1)/Cargo.toml" -- click 1 1; echo \\"x\\"'),
            ("Bash", 'echo "C:\\\\"; target/debug/ai-cu.exe --config "a;b.toml" click 1 1'),
            ("PowerShell", 'ls "D:\\x\\"; target/debug/ai-cu.exe --config "D:/x (1)/c.toml" click 1 1'),
            ("Bash", "echo \\\"x\\\"; bash -c \"target/debug/ai-cu.exe --config 'a;b' click 1 1\""),
            ("PowerShell", "Write-Host \u201cok\u201d; target/debug/ai-cu.exe --config \"D:/x (1)/c.toml\" click 1 1"),
            # 奇数のエスケープした引用符: 近似の走査も閉じないので、エスケープの字が次の 1 字を読み飛ばす走査でも読む
            ("Bash", "echo It\\'s done; target/debug/ai-cu.exe --config \"a;b.toml\" click 1 1"),
            ("Bash", 'echo \\"; target/debug/ai-cu.exe --config "a;b.toml" click 1 1'),
            ("PowerShell", 'Write-Host `"; target/debug/ai-cu.exe --config "D:/x (1)/c.toml" click 1 1'),
        ]

    def allowed_continuations(self):
        return [
            ("Bash", "ai-cu run a.json \\\n--dry-run"),  # 決められる形では消さない文字列を読まない
        ]

    def test_denied(self):
        for tool, cmd in self.denied() + self.denied_continuations() + self.denied_cut_args():
            with self.subTest(tool=tool, cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool=tool), cmd)
                self.assertIsNotNone(g.decide(event(cmd, tool=tool), environ={}))

    def test_allowed(self):
        for tool, cmd in self.allowed() + self.allowed_continuations():
            with self.subTest(tool=tool, cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}, tool=tool), cmd)
                self.assertIsNone(g.decide(event(cmd, tool=tool), environ={}))


class Substitutions(unittest.TestCase):
    """ai-cu の起動の段の直後が開き (バッククォート、$(、(、{) で、段の確かな部分 (最初の引用符より前。引用符が無ければ
    開きに繋がった最後の語より前) でサブコマンドが決まっていなければ止める (D-194)。"""

    D = "target/debug/ai-cu.exe"
    R = "target/release/ai-cu.exe"
    OPT = {"AI_CU_MANUAL_CHECK": "1"}

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d194-")
        cls.base = cls.tmp.replace("\\", "/") + "/base"
        os.makedirs(cls.base + "/ai-cu")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def denied(self):
        d, r = self.D, self.R
        return [
            ("Bash", d + " $(echo run) a.json"),
            ("Bash", d + " `echo run` a.json"),
            ("Bash", d + " `\nrun a.json"),  # D-193 で緩んだ形 (bash では置き換えの開き)
            ("Bash", d + ' "$(echo run)" a.json'),
            ("Bash", d + " {run,a.json}"),  # 波かっこの展開
            ("PowerShell", d + " (echo run) a.json"),
            ("PowerShell", d + " {run} a.json"),  # スクリプトブロックの字が引数になる
            ("Bash", d + '$(echo " run a.json")'),  # 起動の語が開きに繋がる
            ("Bash", d + " --config ${CFG}/t.toml click 1 2"),
            ("PowerShell", d + " --config ${env:TEMP}/t.toml click 1 2"),
            ("Bash", d + " --config $(pwd)/t.toml click 1 2"),
            ("Bash", d + " config $(echo set) allow.keys x"),
            ("Bash", d + ' --config "a shot $(pwd)/t.toml" click 1 2'),  # 引用した値の中の字はサブコマンドでない
            ("Bash", d + ' --config "a shot b$(pwd)/t.toml" click 1 2'),
            ("Bash", "cargo run -- $(echo click) 1,2"),
            ("Bash", "cargo run $(echo click) 1,2"),
            ("Bash", "cargo $(echo run) -- click 1,2"),
            ("Bash", "cargo +stable $(echo run) -- click 1,2"),
            ("Bash", "cargo `echo run` click 1,2"),
            ("Bash", "python c.py " + d + " $(echo mcp)"),
            ("Bash", "bash -c '" + d + " $(echo run) a.json'"),  # 単引用符の中身は再帰した先で同じ規則
            ("Bash", r + " config $(echo set) allow.keys x"),
            ("Bash", r + " $(echo config) set allow.keys x"),
            # 素朴な分け方だけが止める形 (近似の走査は単引用符の中と読む)
            ("Bash", "echo \\\" ' ; " + d + " $(echo run) a.json '"),
            ("Bash", "echo \\\" ' ; " + d + " ({run}) a.json '"),  # 区切りが続く
            ("Bash", d + " --dry-run $(echo run) a.json"),  # 安全な印があっても、サブコマンドが決まっていなければ止める
            ("Bash", 'X="1" cargo $(echo run) -- click 1,2'),  # 確かな部分から cargo が消えても止める
            # $( の後ろの段は切らずに全体を読む (変更の前から止まる。引用した値の中の ) で引数を切らない)
            ("Bash", "x=$(" + d + ' --config "a)b.toml" click 1 2)'),
            ("Bash", "x=$(" + d + " --config 'a)b' $(echo run) a.json)"),  # ) より前に引用符があれば開きのまま
            # ) より前に ( かエスケープがあれば、その ) は置き換えの閉じと決められない
            ("PowerShell", '"$(' + d + ' --config (pwd) $(echo click) 1 2)"'),
            ("Bash", 'echo "$(' + d + ' --config a\\)b $(echo run) a.json)"'),
            ("Monitor", d + " `\nrun a.json"),  # Monitor も bash の読み
            # 起動のパスを置き換えで前置きした形: ) より後ろに起動の語があれば、開きのまま
            ("Bash", '"$(pwd)/' + d + '" $(echo run) a.json'),
            ("Bash", '"$(pwd)/' + d + '" --config "$(pwd)/target/t.toml" click 100 100'),
            ("Bash", 'python c.py "$(pwd)/' + d + '" $(echo mcp)'),
            ("PowerShell", '& "$(Get-Location)/' + d + '" (echo run) a.json'),
            # 引用した値の中の -h や --dry-run を、安全な印に数えない
            ("Bash", d + ' type "df -h $(pwd)"'),
            ("Bash", 'cargo run -- type "df -h $(pwd)"'),
            ("Bash", d + ' click 1 2 --text "--dry-run $(echo x)"'),
        ]

    def denied_stricter(self):
        """厳しくなる側 (偽陽性) の固定。サブコマンドを置き換え・かっこ・継続・引用した値より前に書けば通る。"""
        d = self.D
        return [
            ("Bash", d + ' --config "$(pwd)/t.toml" shot'),
            ("Bash", d + " --config=$(pwd)/t.toml shot"),
            ("Bash", d + " --config ${CFG}/t.toml shot"),
            ("Bash", d + ' --config "a.toml" shot --out $(pwd)/a.png'),  # 最初の引用符から後ろは確かな部分でない
            ("Bash", "cargo ${SUB} --all"),
            ("Bash", "python scripts/x.py " + self.base + '/ai-cu --out "$(pwd)/o.json"'),
            ("Bash", 'echo \\"x\\"; ' + d + ' --config "D:/x (1)/c.toml" shot'),  # 決められない形: 引用符の中の ( も開き
            ("PowerShell", d + " `\nshot --out a.png # c"),  # コメントがあると継続を消さない側も読む
            ("PowerShell", d + " --config ${env:TEMP}/t.toml shot"),
            ("Bash", "cargo run --manifest-path $(pwd)/x/Cargo.toml"),
            ("Bash", "cargo run --manifest-path $(pwd)/x/Cargo.toml --example fixture_window"),  # --example を前に書けば通る
            ("Bash", 'RUSTFLAGS="-Dwarnings" cargo build $(echo x)'),  # cargo の前の引用した代入
            # バッククォートの閉じは開きと分けられない ($( ) で書けば通る)
            ("Bash", "out=`" + d + " windows`"),
            ("Bash", "x=`" + d + "`"),
            ("Bash", "v=`cargo --version`"),
            ("Bash", "out=`bash -c '" + d + " windows'`"),  # シェルの起動がバッククォートの中
            ("Bash", "bash -c '" + d + " windows' $(echo x)"),  # シェルの引数の後ろに置き換えが続く
            ("Bash", d + ' run "$(pwd)/a.json" --dry-run'),  # 安全な印が置き換えの後ろ (変更の前から止まる。前に書けば通る)
            ("Bash", d + " --version $(echo)"),  # サブコマンドの無い印だけの起動の後ろに開き
            ("Bash", 'echo "the `ai-cu` binary"'),  # bash では置き換えとして走る (単引用符なら通る)
            # 起動のパスやその前の代入を引用すると、確かな部分から起動が消える (引用符を外すか、置き換えを前の文で変数に取る)
            ("Bash", '"' + d + '" shot --out "$(pwd)/target/a.png"'),
            ("PowerShell", '& "' + d + '" shot --out (Join-Path $PWD a.png)'),
            ("Bash", 'AI_CU_CONFIG="target/t.toml" ' + d + " shot --out $(pwd)/a.png"),
            ("PowerShell", 'Write-Host "uses `ai-cu` here"'),  # PowerShell ではエスケープだが、開きと分けない
        ]

    def denied_shell(self):
        """二重引用符のシェルの中は、最後の段の起動の後ろが開きなら、サブコマンドが字面にあっても止める (D-194)。"""
        d = self.D
        return [
            ("Bash", 'bash -c "' + d + ' $(echo run) a.json"'),
            ("Bash", 'bash -c "cargo $(echo run) -- click 1,2"'),  # シェルの中でも cargo のサブコマンド無しを見る
            ("Bash", 'powershell -Command "' + d + ' $(echo run) a.json"'),
            ("Bash", 'bash -c "cargo run -- $(echo click) 1,2"'),
            ("Bash", 'bash -c "' + d + " --config 'a shot $(pwd)/t.toml' click 1 2\""),
            ("Bash", 'bash -c "' + d + ' shot --out $(pwd)/target/a.png"'),  # 厳しくなる側 (単引用符で囲めば通る)
            # 入れ子: 中身の最後の段がまたシェルなら、印を引き継ぐ
            ("Bash", 'wsl bash -c "' + d + ' $(echo run) a.json"'),
            ("Bash", "bash -c \"bash -c '" + d + " $(echo run) a.json'\""),
        ]

    def denied_opt_in(self):
        r = self.R
        return [
            ("Bash", r + " $(echo config) set allow.keys x"),
            ("Bash", r + " config $(echo set) allow.keys x"),
            ("Bash", r + " $(echo run) a.json"),
            ("Bash", r + " con$(echo fig) set allow.keys x"),  # 開きに繋がった断片はサブコマンドでない
            ("Bash", r + ' --config "a b $(echo x)" config set allow.keys x'),
            ("Bash", r + " config s$(echo et) allow.keys x"),  # 変更の前から止まる
            ("Bash", 'bash -c "' + r + ' con$(echo fig) set allow.keys x"'),
        ]

    def allowed(self):
        d = self.D
        return [
            ("Bash", d + ' shot --out "$(pwd)/target/a.png"'),
            ("Bash", d + " validate $(ls target/*.json)"),
            ("Bash", d + " config show $(echo x)"),
            ("Bash", "out=$(" + d + " windows)"),
            ("Bash", "(" + d + " windows)"),
            ("Bash", d + "; echo $(date)"),
            ("Bash", d + " | cat"),
            ("Bash", d + " && (echo x)"),
            ("Bash", d + ' validate a.json && echo "ok (1)"'),
            # 二重引用符の中の置き換えは ) で段が切れない: 隣の $( を起動の引数の開きに数えない
            ("Bash", 'echo "$(' + d + ' windows)$(date)"'),
            ("Bash", 'echo "$(cargo --version) $(rustc --version)"'),
            ("Bash", "cargo run --example fixture_window $(echo x)"),
            ("Bash", "cargo test $(echo x)"),
            ("Bash", "cargo build $(echo --release)"),
            ("Bash", "x=$(basename " + d + " .exe)"),
            ("Bash", "n=$(grep ai-cu run.log)"),
            # 厳しくなる側の対: サブコマンドを前に書けば通る
            ("Bash", "python scripts/x.py " + self.base + "/ai-cu --out o.json"),
            ("Bash", 'echo \\"x\\"; ' + d + ' shot --config "D:/x (1)/c.toml"'),
            ("Bash", d + ' shot --config "a.toml" --out $(pwd)/a.png'),
            # シェルの中: 最後の段が ai-cu でない、単引用符の中身、ai-cu の無い中身
            ("Bash", 'bash -c "' + d + ' windows; echo $(date)"'),
            ("Bash", "bash -c '" + d + ' shot --out "$(pwd)/target/a.png"\''),
            ("Bash", 'bash -c "echo $(date)"'),
            ("Bash", "out=$(bash -c '" + d + " windows')"),
            ("Bash", d + ' run --dry-run "$(pwd)/a.json"'),
            ("Bash", d + ' click 1 2 --dry-run --config "$(pwd)/target/t.toml"'),
            ("Bash", 'bash -c "cargo test $(echo x)"'),
            ("Bash", "echo 'the `ai-cu` binary'"),
            ("Bash", "AI_CU_CONFIG=target/t.toml " + d + " shot --out $(pwd)/a.png"),
            ("PowerShell", "& " + d + " shot --out (Join-Path $PWD a.png)"),
            ("Bash", 'out="$(pwd)/target/a.png"; "' + d + '" shot --out "$out"'),  # 置き換えを前の文で変数に取る
            ("Bash", "cargo run --example fixture_window --manifest-path $(pwd)/x/Cargo.toml"),
            ("Bash", "v=$(cargo --version)"),
        ]

    def allowed_opt_in(self):
        r = self.R
        return [
            ("Bash", r + ' type "$(cat target/x.txt)"'),
            ("Bash", r + " run $(ls target/a.json)"),
        ]

    def test_denied(self):
        for tool, cmd in self.denied() + self.denied_stricter() + self.denied_shell():
            with self.subTest(tool=tool, cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool=tool), cmd)
                self.assertIsNotNone(g.decide(event(cmd, tool=tool), environ={}))

    def test_denied_opt_in(self):
        for tool, cmd in self.denied_opt_in():
            with self.subTest(tool=tool, cmd=cmd):
                self.assertTrue(g.violation(cmd, environ=self.OPT, tool=tool), cmd)

    def test_allowed(self):
        for tool, cmd in self.allowed():
            with self.subTest(tool=tool, cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}, tool=tool), cmd)
                self.assertIsNone(g.decide(event(cmd, tool=tool), environ={}))

    def test_allowed_opt_in(self):
        for tool, cmd in self.allowed_opt_in():
            with self.subTest(tool=tool, cmd=cmd):
                self.assertFalse(g.violation(cmd, environ=self.OPT, tool=tool), cmd)


class TokenReadings(unittest.TestCase):
    """段を語に分ける読みを足す (D-197): 今の読み (shlex) に、語の途中の引用符も範囲の始まりと読む「引用の読み」を足し、
    エスケープの字が次の 1 字を語に入れる「エスケープの読み」を足し、どれかの読みで起動が見つかれば止める。
    今の読みは残すので、直す前に止まる形は止まったまま。"""

    D = "target/debug/ai-cu.exe"
    R = "target/release/ai-cu.exe"
    OPT = {"AI_CU_MANUAL_CHECK": "1"}

    def denied_quote(self):
        d = self.D
        return [
            # 値に空白のある引用した代入で、頭の語がずれる
            ("Bash", 'RUSTFLAGS="-D warnings" ' + d + " run a.json"),
            ("Monitor", 'RUSTFLAGS="-D warnings" ' + d + " run a.json"),
            ("Bash", 'X="a b" cargo run -- click 1 2'),
            ("Bash", "X='a b' " + d + " run a.json"),
            ("Bash", 'A="1 2" B="3 4" ' + d + " click 1 2"),
            ("Bash", 'echo "it works" && RUSTFLAGS="-D warnings" cargo run -- type hi'),
            ("Bash", "bash -c 'X=\"a b\" " + d + " run a.json'"),
            # 引用した値の中の語が、サブコマンドや安全な印に見える
            ("Bash", d + ' --config="a shot" click 1 2'),
            ("Bash", d + ' type x="a --dry-run"'),
            # エスケープした引用符の入れ子のシェル (残った \\" の後ろの basename が ai-cu と読める)
            ("Bash", 'bash -c "bash -c \\"' + d + ' run a.json\\""'),
            ("Bash", 'bash -c "bash -c \\"bash -c \\\\\\"' + d + ' run a.json\\\\\\"\\""'),
            ("Bash", 'bash -c "X=\\"a b\\" ' + d + ' run a.json"'),
            # 番人 (直す前から止まる)
            ("Bash", 'X="1" ' + d + " run a.json"),
            # 2 段目が二重引用符の中から始まり、引用符の対が逆になる。引用の読みだけにすると通る (今の読みを残す理由)
            ("Bash", '"$(pwd)/' + d + '" --config "$(pwd)/target/t.toml" click 100 100'),
        ]

    def denied_quote_stricter(self):
        d = self.D
        return [
            # 最後の語にエスケープの字が残り (windows\、--dry-run\)、未知の語として実入力と読む。中身を単引用符で囲めば通る
            ("Bash", 'bash -c "bash -c \\"' + d + ' windows\\""'),
            ("Bash", 'bash -c "bash -c \\"' + d + ' config show\\""'),
            ("Bash", 'bash -c "bash -c \\"' + d + ' run a.json --dry-run\\""'),
            # 代入の後ろの cargo と ai-cu が頭と読めるようになり、後ろの置き換えが D-194 の判定に掛かる。export を先の文に分ければ通る
            ("Bash", 'RUSTFLAGS="-D warnings" cargo test --jobs $(nproc)'),
            ("Bash", 'RUSTFLAGS="-D warnings" cargo test > "$(pwd)/target/t.log" 2>&1'),
            ("Bash", 'AI_CU_CONFIG="target/my cfg.toml" ' + d + " shot --out $(pwd)/a.png"),
        ]

    def denied_quote_opt_in(self):
        r = self.R
        return [
            ("Bash", 'X="a b" ' + r + " config set allow.keys x"),
            # 厳しくなる側: エスケープの残った頭 \\"target/release/ai-cu.exe を、release でない直接の起動と読む
            ("Bash", 'bash -c "bash -c \\"' + r + ' run a.json\\""'),
            ("Bash", 'AI_CU_CONFIG="target/my cfg.toml" ' + r + " run $(pwd)/a.json"),
        ]

    def allowed_quote(self):
        d = self.D
        return [
            ("Bash", 'export RUSTFLAGS="-D warnings"; cargo test --jobs $(nproc)'),
            ("Bash", "bash -c 'bash -c \"" + d + " run a.json --dry-run\"'"),
            ("Bash", 'RUSTFLAGS="-D warnings" cargo test'),
            ("Bash", 'RUSTFLAGS="-D warnings" cargo build --release'),
            ("Bash", 'RUSTFLAGS="-D warnings" ' + d + " shot --out target/a.png"),
            ("Bash", 'AI_CU_CONFIG="target/my cfg.toml" ' + d + " windows"),
            ("Bash", 'git -C D:/x commit -m "a b"'),
            ("Bash", "echo \"a b\" 'c d'"),
            ("Bash", "bash -c 'bash -c \"" + d + " windows\"'"),
            ("Bash", 'bash -c "bash -c \\"' + d + ' shot --out a.png\\""'),
        ]

    def allowed_quote_opt_in(self):
        r = self.R
        return [
            ("Bash", 'X="a b" ' + r + " run a.json"),
            ("Bash", "bash -c 'bash -c \"" + r + " run a.json\"'"),
        ]

    def denied_esc(self):
        d = self.D
        return [
            # エスケープした引用符の入れ子のシェル: 中身のエスケープを 1 段はがさないと、頭の語が読めない
            ("Bash", 'bash -c "bash -c \\"X=1 ' + d + ' run a.json\\""'),
            ("Bash", 'bash -c "bash -c \\"timeout 5 ' + d + ' run a.json\\""'),
            ("Bash", 'bash -c "bash -c \\"cargo run -- click 1 2\\""'),
            # エスケープした空白で繋いだ語
            ("Bash", d + " --config a\\ shot click 1 2"),
            ("Bash", "X=a\\ b " + d + " run a.json"),
            ("Bash", "bash -c " + d + "\\ run\\ a.json"),
            ("Bash", "cargo run -- --config a\\ shot click 1 2"),
            # 二重引用符の値の中のエスケープした引用符
            ("Bash", d + ' --config "a\\" shot" click 1 2'),
            # 確かな部分の読み直しと cargo の判定も、同じ読みで語を分ける
            ("Bash", d + " --config a\\ shot $(echo click) 1 2"),
            ("Bash", "cargo --config a\\ test $(echo run) -- click 1 2"),
            # 番人 (直す前から止まる)
            ("Bash", 'sh -c "' + d + ' type \\"hi there\\""'),
            ("PowerShell", 'powershell -Command "bash -c `"' + d + ' run a.json`""'),
            ("PowerShell", d + " --config a` shot click 1 2"),
        ]

    def denied_esc_stricter(self):
        d = self.D
        return [
            # 最後の語にエスケープの字が残る読みで、未知の語として実入力と読む。中身を単引用符で囲めば通る
            ("Bash", 'bash -c "bash -c \\"cargo run -- windows\\""'),
            # bash では頭に空白のある別の名前。普通には書かない
            ("Bash", "\\ " + d + " run a.json"),
            # \ は PowerShell のエスケープではないが、道具を問わず読むので印が前の語に入る。印を前に書けば通る
            ("PowerShell", d + " run a.json --out D:\\x\\ --dry-run"),
            # 同じく、--example とサブコマンドが前の語に入る。値の末尾の \ を外せば通る
            ("PowerShell", "cargo run --target-dir D:\\t\\ --example fixture_window"),
            ("PowerShell", d + " --config D:\\cfg\\ find notepad"),
        ]

    def denied_esc_opt_in(self):
        r = self.R
        return [
            ("Bash", r + " --config a\\ show config set allow.keys x"),
            # 厳しくなる側: 今の読みが組んだ中身 X=\ a b\ target/release/… の b\ target/release/… を 1 語の頭と読む
            ("Bash", 'bash -c "X=\\"a b\\" ' + r + ' run a.json"'),
        ]

    def allowed_esc(self):
        d = self.D
        return [
            ("Bash", 'bash -c "echo \\"hi there\\""'),
            ("Bash", 'git -C D:/x commit -m "a b" && echo done\\ now'),
            ("PowerShell", "ls D:\\x\\ ; echo ok"),
            ("Bash", d + " shot --out a\\ b.png"),
            ("Bash", 'bash -c "' + d + ' shot --out \\"target/a b.png\\""'),
            ("PowerShell", d + " shot --out D:\\x\\ y.png"),
            ("PowerShell", d + " run a.json --dry-run --out D:\\x\\"),
            ("PowerShell", "cargo run --target-dir D:\\t --example fixture_window"),
            ("PowerShell", d + " --config D:\\cfg find notepad"),
        ]

    def check(self, cases, environ, denied):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ, tool=tool), denied, cmd)
                self.assertEqual(g.decide(event(cmd, tool=tool), environ=environ) is not None, denied)

    def test_denied_quote(self):
        self.check(self.denied_quote() + self.denied_quote_stricter(), {}, True)
        self.check(self.denied_quote_opt_in(), self.OPT, True)

    def test_allowed_quote(self):
        self.check(self.allowed_quote(), {}, False)
        self.check(self.allowed_quote_opt_in(), self.OPT, False)

    def test_tokens_quote(self):
        for seg, want in [
            ('X="a b" c', ['X="a b"', "c"]),
            ('a "" b', ["a", '""', "b"]),
            ('"a b"c d', ['"a b"c', "d"]),
            ('a "b c" x="d e', ["a", '"b c"', 'x="d', "e"]),  # 閉じていない: 前の語は保ち、後ろは空白で分ける
        ]:
            with self.subTest(seg=seg):
                self.assertEqual(g._tokens(seg, "quote"), want)
        self.assertEqual(g._tokens('X="a b" c'), ['X="a', 'b"', "c"])  # 今の読みは変えない

    def test_denied_esc(self):
        self.check(self.denied_esc() + self.denied_esc_stricter(), {}, True)
        self.check(self.denied_esc_opt_in(), self.OPT, True)

    def test_allowed_esc(self):
        self.check(self.allowed_esc(), {}, False)

    def test_tokens_esc(self):
        for seg, want in [
            ("a\\ b c", ["a\\ b", "c"]),
            ('"a \\" b" c', ['"a \\" b"', "c"]),
            ("'a\\' b", ["'a\\'", "b"]),  # 単引用符の中のエスケープの字は普通の字
            ("a\\", ["a\\"]),
        ]:
            with self.subTest(seg=seg):
                self.assertEqual(g._tokens(seg, "esc"), want)

    def test_payload_word(self):
        for tok, mode, want in [
            ('"bash -c \\"x y\\""', "esc", 'bash -c "x y"'),
            ("a\\ b", "esc", "a b"),
            ("'a\\ b'", "esc", "a\\ b"),
            ('"a"', None, "a"),
            ('"a\\"b"', "quote", 'a\\"b'),
        ]:
            with self.subTest(tok=tok, mode=mode):
                self.assertEqual(g._payload_word(tok, mode), want)

    def slow_case_makers(self):
        # (長さ k の入力を作る関数, 判定のテストの n, 速さのテストの n)。速さの n は小さい方が下限を超える大きさ (D-205)
        return [
            (lambda k: self.D + " shot " + 'x="a b" ' * k, 5000, 10000),
            (lambda k: self.D + " shot " + 'a\\ b "c\\"d" ' * k, 3000, 10000),
            (lambda k: 'bash -c "bash -c \\"bash -c \\\\\\"echo ' + "x " * k + '\\\\\\"\\""', 700, 2000),
        ]

    def slow_cases(self):
        return [make(n) for make, n, _ in self.slow_case_makers()]

    def test_same_text_is_read_once(self):
        # 読みはシェルの入れ子ごとに掛かる。1 回の判定の間は結果を覚える (_MEMO) ので、同じ中身を 2 度読まない
        calls = []
        real = g._invocations_in

        def spy(*args):
            calls.append(args)
            return real(*args)
        with mock.patch.object(g, "_invocations_in", spy):
            g.violation(self.slow_cases()[-1], environ={}, tool="Bash")
        self.assertGreater(len({args[1] for args in calls}), 2)  # 3 段目まで読んでいる
        self.assertEqual(len(calls), len(set(calls)))

    def test_token_readings_stay_fast(self):
        for make, _, n in self.slow_case_makers():
            with self.subTest(head=make(1)[:40]):
                assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n)


class FoldedSubstitutions(unittest.TestCase):
    """閉じた置き換え ($( )、${ }、bash のバッククォートの対) を目印 1 字に畳んだ文字列と、置き換えの中身も読み、
    どれかの読みで起動が見つかれば止める (D-198)。今の読みは残すので、直す前に止まる形は止まったまま。"""

    D = "target/debug/ai-cu.exe"
    R = "target/release/ai-cu.exe"
    RUN = D + " run a.json"
    P = 'X="$(pwd)/t" '  # 置き換えを値に持つ代入の前置
    TOP = "$(git rev-parse --show-toplevel)"  # 中身に空白のある置き換え
    OPT = {"AI_CU_MANUAL_CHECK": "1"}

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d198-")
        cls.folder = cls.tmp.replace("\\", "/") + "/base/ai-cu"
        os.makedirs(cls.folder)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def denied_prefix(self):
        """置き換えを値に持つ代入や、置き換えを含む前置きの後ろの起動。"""
        d, r, run, p = self.D, self.R, self.RUN, self.P
        return [
            ("Bash", 'AI_CU_CONFIG="$(pwd)/target/t.toml" ' + run),
            ("Monitor", 'AI_CU_CONFIG="$(pwd)/target/t.toml" ' + run),
            ("Bash", "AI_CU_CONFIG=$(pwd)/target/t.toml " + run),
            ("Bash", "AI_CU_CONFIG=`pwd`/target/t.toml " + run),
            ("Bash", "X=${HOME}/t.toml " + run),
            ("Bash", 'X="$(dirname "$(pwd)")/t.toml" ' + run),
            ("Bash", "X=$((1 + (2)))/t " + run),
            ("Bash", p + "cargo run -- click 1 2"),
            ("Bash", p + "python c.py " + d + " mcp"),
            ("Bash", p + r + " run a.json"),
            ("Bash", "${PRE} " + p + run),
            ("Bash", '${A}${B} ' + p + run),
            ("Bash", '"${A}" "${B}" run a.json'),
            # 起動先が変数
            ("Bash", p + '"${EXE}" run a.json'),
            ("Bash", 'python "$(pwd)/c.py" "${EXE}" mcp'),
            # launcher の引数
            ("Bash", 'timeout "$(echo 5)" ' + run),
            ("Bash", 'timeout "$(a)$(b)" ' + run),
            ("Bash", "timeout ${T}s " + run),
            ("PowerShell", 'timeout "${T}s" ' + run),
            ("Bash", "timeout $(echo 5)s " + run),
            ("Bash", "timeout ${T}s cargo run -- click 1 2"),
            ("Bash", "env ${K}=b " + run),
            ("Bash", 'env -C "$(pwd)/x" ' + run),
            # 前の文の $'…' の中のエスケープした引用符で、対がずれない
            ("Bash", "echo $'it\\'s'; " + p + run),
            ("Bash", "X=\"$(echo $'a\\')')/t\" " + run),
        ]

    def denied_after_mark(self):
        """置き換えを前置した起動の引数にも、D-194 の約束 (置き換えより前にサブコマンドと安全な印を書く) を当てる。"""
        d, p = self.D, self.P
        return [
            ("Bash", p + d + " $(echo run) a.json"),
            ("Bash", p + d + " --dry-run $(echo run) a.json"),
            ("Bash", p + d + ' type "$(cat f)" --dry-run'),
            ("Bash", p + d + " config $(echo set) a b"),
            ("Bash", p + "cargo $(echo run) -- click 1 2"),
            ("Bash", p + 'cargo run --bin "$(echo ai-cu)" -- click 1 2'),
        ]

    def denied_shell(self):
        run = self.RUN
        return [
            ("Bash", 'bash -c "cd $(pwd) && ' + run + '"'),
            ("PowerShell", 'bash -c "cd $(pwd) && ' + run + '"'),
            ("PowerShell", 'powershell -Command "cd $(pwd); ' + run + '"'),
            ("Bash", "bash -c '" + self.P + run + "'"),
            ("Bash", "bash -c \"X='a b' " + self.D + ' run $(cat f)"'),
            ("Bash", 'bash -c "timeout ${T}s ' + run + '"'),
            ("Bash", 'bash -c "cd $(pwd) && \\"${EXE}\\" run a.json"'),
            # エスケープした置き換えは内側のシェルが読む
            ("Bash", 'bash -c "cd \\$(pwd) && ' + run + '"'),
            ("Bash", 'bash -c "X=\\${HOME}/t ' + run + '"'),
            ("PowerShell", 'powershell -Command "cd `$(pwd); ' + run + '"'),
        ]

    def denied_body(self):
        """置き換えの中の起動。二重引用符の中の置き換えは && や ; で段が切れない。"""
        run = self.RUN
        return [
            ("Bash", "out=$(" + self.P + run + ")"),
            ("Bash", "out=$(X=${HOME}/t " + run + ")"),
            ("Bash", "out=`X=${HOME}/t " + run + "`"),
            ("Bash", 'out="$(cd x && ' + run + ')"'),
            ("Bash", 'out="$(cd "$(pwd)" && ' + run + ')"'),
            ("Bash", 'out=$(bash -c "cd $(pwd) && ' + run + '")'),
            ("Bash", 'echo "${Y:-$(X=$(pwd)/t ' + run + ')}"'),
            ("PowerShell", '$x = "$(cd (pwd); ' + run + ')"'),
        ]

    def guards(self):
        """退行の番人 (直す前から止まる)。"""
        return [
            ("Bash", 'X="${HOME}/t.toml" ' + self.RUN),
            ("Bash", 'X="${Y:-it\'s}/t" ' + self.RUN),
            ("Bash", self.P + 'python x.py "$(pwd)/' + self.D + '" mcp'),
        ]

    def denied_stricter(self):
        """厳しくなる側 (通っていた形が止まる)。回り道は D-198。"""
        d, p, f = self.D, self.P, self.folder
        return [
            # サブコマンドか安全な印が置き換えより後ろにある、置き換えを前置した起動。前置が無いときと同じに止まる
            ("Bash", p + d + ' --config "$(pwd)/t.toml" shot'),
            ("Bash", p + d + ' run "$(pwd)/a.json" --dry-run'),
            ("Bash", p + "cargo +$(cat f) test"),
            ("Bash", p + 'cargo --version "$(echo)"'),
            # 変数の後ろに実入力のサブコマンドと同じ字。$NAME の形は前から止まる
            ("Bash", "${NPM} run build"),
            ("Bash", "python build.py ${TARGET} run"),
            ("Bash", 'python x.py "${N:-3}" run'),
            ("Bash", 'python x.py "${1}" wait 5'),
            # シェルの引数の変数と、置き換えだけの語の後ろの変数。"$NAME" なら、前者は前から止まり、後者は通る
            ("Bash", 'bash "${SCRIPT}" run'),
            ("PowerShell", 'powershell -File "${S}" run'),
            ("Bash", '"${PY}" "${S}" run'),
            ("Bash", '"$(which python)" "${S}" run'),
            ("Bash", "timeout ${T} wait"),
            # 置き換えの中、シェルの中身、launcher の後ろの、サブコマンドが置き換えより後ろの形
            ("Bash", 'out="$(cd x && ' + d + ' --config "$(pwd)/t.toml" shot)"'),
            ("Bash", 'bash -c "cd $(pwd) && cargo -C $(x) test"'),
            ("Bash", "timeout ${T}s cargo +$(cat f) test"),
            # python に渡す ai-cu という名前の語。置き換えが無いときと同じに止まる
            ("Bash", 'python "$(pwd)/x.py" --project ai-cu add'),
            ("Bash", 'bash -c "cd $(pwd) && python x.py ' + f + ' foo"'),
            # 置き換えだけの語と、launcher の後ろの置き換えを含む語は読み飛ばす
            ("Bash", '"$(which strings)" ' + d + " run"),
            ("Bash", 'time "' + self.TOP + '/x.sh" ' + d + " run"),
            # ai-cu という名前のフォルダを python に渡し、D-192 の緩めに当たらない形。置き換えが無いときと同じに止まる
            ("Bash", 'python "$(pwd)/x.py" ' + f + " foo 2>&1 | tail -5"),
            ("Bash", "cp a b; python ${S}/x.py " + f + " foo"),  # 前の段が読むだけなら通す (D-269。allowed)
            ("Bash", 'out="$(cd x && python x.py ' + f + ' foo)"'),
            # 置き換えの外のヒアドキュメントの本文
            ("Bash", "cat > f <<'EOF'\nX=${HOME}/t ai-cu run a.json\nEOF"),
        ]

    def denied_opt_in(self):
        r, p = self.R, self.P
        return [
            ("Bash", p + r + " config set allow.keys x"),
            ("Bash", 'bash -c "cd $(pwd) && ' + r + ' config set allow.keys x"'),
            # 厳しくなる側: 区切りの無い置き換えを前置したパスは、release と読めない
            ("Bash", "$(x)" + r + " run a.json"),
            ("Bash", p + r + ' --config "$(pwd)/t.toml" run a.json'),
            # 変数や置き換えで組んだ release のパスは、場所が字面で決まらない (D-219)
            ("Bash", '"$(pwd)/' + r + '" run a.json'),
            ("Bash", "${ROOT}/" + r + " run a.json"),
        ]

    def allowed(self):
        d, p, f = self.D, self.P, self.folder
        return [
            ("Bash", p + d + " shot --out target/a.png"),
            ("Bash", p + d + ' shot --out "$(pwd)/a.png"'),
            ("Bash", p + d + " run --dry-run a.json"),
            ("Bash", p + d + " --config ${CFG} shot"),
            ("Bash", p + "cargo run -- validate a.json"),
            ("Bash", p + "cargo run --bin xtask -- click"),
            ("Bash", p + "cargo test $(echo x)"),
            ("Bash", 'bash -c "cd $(pwd) && ' + d + ' windows"'),
            ("Bash", 'out="$(cd "$(pwd)" && ' + d + ' windows)"'),
            ("Bash", "timeout ${T}s " + d + " windows"),
            ("Bash", "timeout ${T}s cargo test"),
            ("Bash", '"' + self.TOP + '/x.sh" ' + d + " run"),  # launcher が無ければ、置き換えを含む語が頭
            # ${NAME} は $NAME と同じに読み、引数の切れ目に数えない
            ("Bash", d + ' --config "${CFG}" shot'),
            ("PowerShell", d + ' --config "${CFG}" shot'),
            ("Bash", d + ' --config "${CFG:-t.toml}" shot'),
            ("Bash", d + ' --config="${CFG}" --dry-run run a.json'),
            ("Bash", d + ' run "${F}" --dry-run'),
            ("Bash", 'cargo -C "${DIR}" test'),
            ("Bash", 'cargo "+${TC}" test'),
            ("Bash", 'cargo --manifest-path "${R}/Cargo.toml" test'),
            # cargo run -p "${P}" -- serve --port 80 は D-204 で止まる側へ移した (SubstitutionFamily.test_denied)
            # ai-cu の字が起動でない
            ("Bash", 'echo "$(date) ai-cu run finished at $(hostname)"'),
            ("PowerShell", 'Write-Output "$(Get-Date) ai-cu run"'),
            ("Bash", "x=$(basename " + d + " .exe)"),
            ("Bash", 'git commit -m "$(cat f) ai-cu run a.json"'),
            ("Bash", "echo 'X=$(pwd)/t ' " + self.RUN),
            ("Bash", "$(which npm) run build"),
            ("Bash", 'for f in $(ls)/x; do echo "ai-cu run ${f}"; done'),
            # 置き換えの中のヒアドキュメントの文章は読まない。その中のバッククォートも
            ("Bash", "git commit -m \"$(cat <<'EOF'\nai-cu run a.json\nEOF\n)\""),
            ("Bash", "gh pr create --body \"$(cat <<'EOF'\n- `cd x && ai-cu run a.json` is denied\nEOF\n)\""),
            # フォルダの緩め (D-165、D-192) は畳んだ読みにも当てる
            ("Bash", "python x.py " + f + ' foo; echo "$(date)"'),
            ("Bash", "python x.py " + f + ' foo && echo "${X}"'),
            ("Bash", 'python "$(pwd)/x.py" ' + f + " foo"),
            ("Bash", p + "python x.py " + f + " foo"),
            ("Bash", "echo a; python ${S}/x.py " + f + " foo"),  # D-269
        ]

    def allowed_opt_in(self):
        r = self.R
        return [
            ("Bash", self.P + r + " run a.json"),
            ("Bash", r + ' --config "${CFG}" run a.json'),
            ("Bash", "python docs/manual-check/mcp_client.py " + r + ' --config "${CFG}" mcp -- x'),
        ]

    def check(self, cases, environ, denied):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ, tool=tool), denied, cmd)
                self.assertEqual(g.decide(event(cmd, tool=tool), environ=environ) is not None, denied)

    def test_denied(self):
        self.check(self.denied_prefix() + self.denied_after_mark(), {}, True)
        self.check(self.denied_shell() + self.denied_body(), {}, True)
        self.check(self.guards(), {}, True)

    def test_denied_stricter(self):
        self.check(self.denied_stricter(), {}, True)

    def test_allowed(self):
        self.check(self.allowed(), {}, False)

    def test_opt_in(self):
        self.check(self.denied_opt_in(), self.OPT, True)
        self.check(self.allowed_opt_in(), self.OPT, False)
        self.check(self.allowed_opt_in(), {}, True)

    def test_every_known_head_is_kept(self):
        # launcher の後ろの置き換えを含む語でも、段の頭なら中身を読む語は読み飛ばさない (_is_known_head)
        for rest in (
            "/" + self.D + '" run a.json',
            '/cargo" run -- click 1 2',
            "/bash\" -c '" + self.RUN + "'",
            '/python" c.py ' + self.D + " mcp",
        ):
            self.check([("Bash", 'time "' + self.TOP + rest)], {}, True)

    def test_fold(self):
        # 字面の名前を引くだけでない置き換えは FOLDED_UNK (D-206。名前を引くだけのものは SubstitutionFamily.test_marks)
        s, v = g.FOLDED_UNK, g.FOLDED_VAR
        for tool, text, want, bodies in [
            ("Bash", "a $(b) c", "a " + s + " c", ["b"]),
            ("Bash", 'X="$(a "$(b c)")/t" d', 'X="' + s + '/t" d', ["b c", 'a "' + s + '"']),
            ("Bash", "`a b`/c", s + "/c", ["a b"]),
            ("Bash", "$((1 + (2)))x", s + "x", ["(1 + (2))"]),
            ("Bash", "${A} ${A:-x} ${A:-$(b)}", v + " " + v + " " + s, ["b"]),
            ("Bash", '"${A:-it\'s}" b', '"' + v + '" b', []),
            ("Bash", "\"${A:-$'x}\" b", '"' + v + '" b', []),
            ("Bash", "'$(a)' b", "'$(a)' b", []),
            ("Bash", "\\$(a) b", "\\$(a) b", []),  # 引用符の外のエスケープは置き換えでない
            ("Bash", '"\\$(a)" b', '"' + s + '" b', ["a"]),  # 二重引用符の中は内側のシェルが読む
            ("Bash", "$(echo $'a\\')') b", s + " b", ["echo $'a\\')'"]),
            ("Bash", "$(a b", "$(a b", []),  # 閉じないものは元の字のまま
            ("Bash", "$(a ${b} c", "$(a " + v + " c", []),
            ("Bash", "$(cat <<E\n`x`\nE\n) b", s + " b", ["cat <<E\n\nE\n"]),  # 本文の行を空にした字だけを読む (D-206)
            ("PowerShell", "a `\n b `$(c) $(d)", "a `\n b `$(c) " + s, ["d"]),
        ]:
            with self.subTest(tool=tool, text=text):
                self.assertEqual(g._fold_substitutions(text, tool), (want, bodies))

    def test_fold_is_total(self):
        # 例外は hook が黙って通す側に倒れるので、深い入れ子でも例外を出さない。畳んだ文字列は元より長くならない
        for text in ("$(" * 20000, "$(" * 20000 + ")" * 20000, "`" * 20001, "${" * 20000, '"$(' * 20000, "$(x)" * 20000):
            for tool in ("Bash", "PowerShell", None):
                with self.subTest(head=text[:8], tool=tool):
                    folded, bodies = g._fold_substitutions(text, tool)
                    self.assertLessEqual(len(folded), len(text))
                    self.assertLessEqual(sum(map(len, bodies)), len(text))

    def test_stays_fast(self):
        for unit, n in (('X="$(a)/t" ', 3000), ('"${A}" ', 8000)):
            with self.subTest(head=unit):
                self.assertTrue(assert_scales_linearly(
                    self, lambda k: g.violation(unit * k + self.RUN, environ={}, tool="Bash"), n))


class EscapedSeparators(unittest.TestCase):
    """エスケープした区切りの字 (\\; \\| `; など) があれば、そこで切らない分け方も足して読み、どれかの分け方で起動が見つかれば
    止める (D-200)。今の分け方は残すので、直す前に止まる形は止まったまま。足した分け方の 1 段と先頭の段の緩め
    (D-165、D-192) は、その分け方の段と繋ぎで決め直す。"""

    D = "target/debug/ai-cu.exe"
    R = "target/release/ai-cu.exe"
    OPT = {"AI_CU_MANUAL_CHECK": "1"}

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d200-")
        cls.base = cls.tmp.replace("\\", "/") + "/base"
        os.makedirs(cls.base + "/ai-cu")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def denied(self):
        """新しく止まる形 (直す前は通っていた)。"""
        d, b = self.D, self.base
        return [
            ("Bash", "X=a\\;b " + d + " run a.json"),
            ("Bash", d + " --config a\\|shot click 1 2"),
            ("Bash", "X=a\\&b " + d + " run a.json"),
            ("Bash", "X=a\\(b " + d + " run a.json"),
            ("Bash", "X=a\\{b " + d + " run a.json"),
            ("Bash", "X=a\\`b " + d + " run a.json"),
            ("Bash", 'bash -c "X=a\\;b ' + d + ' run a.json"'),
            ("Bash", "bash -c 'X=a\\;b " + d + " run a.json'"),
            ("Bash", "X=a\\;b cargo run -- click 1 2"),
            ("Bash", "echo It\\'s; X=a\\;b " + d + " run a.json"),  # 引用符の開閉を決められない形と重なる
            # 二重引用符の中のエスケープしたバッククォート (D-198 の範囲の外の (d) のうち、段の走査で切れていた形)
            ("Bash", 'X="a\\`b" ' + d + " run a.json"),
            ("Bash", 'bash -c "X=a\\`b ' + d + ' run a.json"'),
            # 足した分け方では先頭の段の後ろがパイプなので、フォルダの緩めを当てない
            ("Bash", f"X=a\\;b python c.py {b}/ai-cu run | cp x {b}/ai-cu.exe"),
            # 二重引用符の中のエスケープした $( (bash では字の $( 。二重引用符の中の ( は区切りでない)
            ("Bash", 'X="a\\$(b" ' + d + " run a.json"),
            ("Bash", 'X="\\$(" ' + d + " run a.json"),
        ]

    def still_denied_approx(self):
        """直す前から止まる形のうち、決められない形の近似の走査 (escape だけ。D-193) が止めている形。
        その走査までエスケープした区切りで切らなくすると通る (PowerShell の \\ はエスケープでなく ; は本物の区切り)。"""
        d = self.D
        return [
            ("PowerShell", "echo It`'s; cd D:\\x\\; " + d + ' --config "a;b" click 1 2'),
            ("PowerShell", "echo It`'s; cd D:\\x\\; " + d + " --config 'a;b' click 1 2"),
        ]

    def still_denied(self):
        """直す前から止まる形の回帰の固定。"""
        b = self.base
        return [
            ("PowerShell", self.D + " --config a`;shot click 1 2"),
            # 引用符の開閉を決められない形では、足した分け方にも近似の走査にも緩めを当てない (D-193 のまま。decided)
            ("Bash", f'python c.py "a;b" {b}/ai-cu run It\\\'s'),
            ("Bash", f'python c.py "a;b" {b}/ai-cu run It\\\'s \\;'),
        ]

    def allowed(self):
        d, b = self.D, self.base
        return [
            ("Bash", "find . -name x -exec ls {} \\;"),
            ("Bash", d + " windows \\; echo click"),
            ("Bash", "echo a\\;b"),
            ("Bash", "printf '%s\\n' a\\|b"),
            ("Bash", 'echo "\\$(date)"; ' + d + " windows"),
            # 足した分け方でも、先頭の段の後ろが ; ならフォルダの緩めが当たる (D-192)
            ("Bash", f"python c.py {b}/ai-cu foo; echo a\\;b"),
        ]

    def check(self, cases, environ, denied):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ, tool=tool), denied, cmd)
                self.assertEqual(g.decide(event(cmd, tool=tool), environ=environ) is not None, denied)

    def test_denied(self):
        self.check(self.denied(), {}, True)

    def test_still_denied_approx(self):
        self.check(self.still_denied_approx(), {}, True)

    def test_still_denied(self):
        self.check(self.still_denied(), {}, True)

    def test_denied_stricter(self):
        # 厳しくなる側: エスケープした区切りの字が release のパスに空白なしで付くと、語が release のパスに当たらない
        # (bash では `;target/release/…` という別の名前)。opt-in があっても止まる
        self.check([("Bash", "\\;" + self.R + " run a.json"), ("Bash", "\\`" + self.R + " run a.json")], self.OPT, True)

    def test_allowed(self):
        self.check(self.allowed(), {}, False)

    def test_opt_in(self):
        ps = [("PowerShell", "ls D:\\x\\; " + self.R + " run a.json")]
        self.check(ps +[("Bash", "X=a\\;b " + self.R + " run a.json")], self.OPT, False)
        self.check(ps, {}, True)

    def test_segmentations(self):
        self.assertEqual(g.segmentations("X=a\\;b c"), [[("X=a\\", ";"), ("b c", None)], [("X=a\\;b c", None)]])
        self.assertEqual(len(g.segmentations("X=a;b c")), 1)
        self.assertEqual(g._scan("a\\;b", escape=True), [("a\\", ";"), ("b", None)])  # D-193 の近似は変えない

    def test_stays_fast(self):
        self.assertTrue(assert_scales_linearly(
            self, lambda k: g.violation("X=a\\;b " * k + self.D + " run a.json", environ={}, tool="Bash"), 8000))


class CommentQuotes(unittest.TestCase):
    """引用符の外のコメント (# から行末。bash の語の頭の # だけの読みと、直前の字を問わない読み。PowerShell の <# … #>) を
    読み飛ばす分け方も足して読み、どれかの分け方で起動が見つかれば止める (D-202)。コメントの中の引用符 (it's) が対になって、
    間の改行と起動を隠す形を塞ぐ。今の分け方は残すので、直す前に止まる形は止まったまま。緩め (D-165、D-192) は分け方ごとに、
    その分け方の段と繋ぎで決める。"""

    D = "target/debug/ai-cu.exe"
    R = "target/release/ai-cu.exe"
    OPT = {"AI_CU_MANUAL_CHECK": "1"}

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d202-")
        cls.base = cls.tmp.replace("\\", "/") + "/base"
        os.makedirs(cls.base + "/ai-cu")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def denied(self):
        """新しく止まる形 (直す前は通っていた)。"""
        d = self.D
        return [
            ("Bash", "echo a # it's\n" + d + " run a.json # it's"),
            ("Monitor", "echo a # it's\n" + d + " run a.json # it's"),
            ("PowerShell", "echo a # it's\n" + d + " run a.json # it's"),
            ("Bash", "echo a #it's\n" + d + " click 1 2 #it's"),
            ("Bash", "( # it's\n" + d + " run a.json # it's\n)"),
            ("Bash", 'bash -c "echo a # it\'s\n' + d + ' run a.json # it\'s"'),
            # PowerShell の複数行のコメント
            ("PowerShell", "<# it's #> " + d + " run a.json <# it's #>"),
            ("PowerShell", "echo a <# it's\n#> ; " + d + " run a.json # it's"),
            # <#> は閉じない (<# の # は閉じに数えない)
            ("PowerShell", "echo a <#> it's #> ; " + d + " run a.json <# it's #>"),
            ("PowerShell", "echo a <#> it's #>\n" + d + " run a.json # it's"),
            # エスケープした区切りの読み (D-200) と重ねた分け方が要る形
            ("Bash", "echo # it's\nX=a\\;b " + d + " run a.json"),
            ("Bash", "echo # it's\nX=a\\;b " + d + " run a.json # it's"),
            # PowerShell の語の頭 ({ と = の直後) の #
            ("PowerShell", "& {# it's\n" + d + " run a.json # it's\n}"),
            ("PowerShell", "$a=#it's\n" + d + " run a.json #it's"),
            ("PowerShell", "echo a,#it's\n" + d + " run a.json #it's"),  # , と閉じた引用符の直後
            ("PowerShell", "echo 'a'#it's\n" + d + " run a.json #it's"),
            # PowerShell の式の中では ] や変数名、演算子の直後の # もコメント
            ("PowerShell", "[int]#it's\n" + d + " run a.json #it's"),
            ("PowerShell", "$a=1+#it's\n" + d + " run a.json #it's"),
            ("PowerShell", "$a#it's\n" + d + " run a.json #it's"),
            # コメントの中の \ とバッククォートは行の継続にならない (; の直後の #)
            ("Bash", "echo a;# x \\\n" + d + " run a.json"),
            ("PowerShell", "echo a;# x `\n" + d + " run a.json"),
            # 前の行のコメントの引用符で隠れ、同じ行の語の途中の # (コメントでない) の後ろにある起動
            ("Bash", "echo # it's\necho a#b; " + d + " run a.json # it's"),
            ("Bash", "echo # it's\necho http://x/y#z && " + d + " run a.json # it's"),
            # コメントの中の安全な印は引数ではない
            ("Bash", d + " run a.json # --dry-run"),
            ("PowerShell", d + " click 1 2 <# --help #>"),
            # コメントの中だけの Unicode の引用符は、コメントの読みを決められない形にしない
            ("Bash", d + " run a.json # don\u2019t --dry-run"),
        ]

    def still_denied(self):
        """直す前から止まる形の回帰の固定。"""
        d, b = self.D, self.base
        return [
            # \ + 空白で # が語の途中になり、; の後ろが走る (今の分け方が止める。分け方を替えずに足す理由)
            ("Bash", "echo a\\ #; " + d + " run a.json"),
            ("Bash", f"python c.py {b}/ai-cu run # it's\n{d} run a.json # it's"),
            ("Bash", "echo a # it's\n" + d + " run a.json"),
        ]

    def allowed(self):
        d, b = self.D, self.base
        return [
            ("Bash", d + " windows # it's fine"),
            ("Bash", "echo ${#x} 'a' # it's"),
            ("Bash", "echo 'a#b' # " + d + " run"),
            ("Bash", "git log --oneline # see " + d + " run later"),
            ("Bash", d + " --help # it's"),
            ("Bash", "echo $# it's'"),
            ("PowerShell", d + " shot <# it's #>"),
            ("PowerShell", "echo a <##> it's\n" + d + " run a.json # it's"),  # <##> で閉じ、後ろは単引用符の中
            ("Bash", "echo a\\ #'; " + d + " run a.json '"),  # \ + 空白で # が語の途中。; から後ろは引用符の中
            # コメントの読みにも 1 段と先頭の段の緩めが当たる (D-165、D-192)
            ("Bash", f"python c.py {b}/ai-cu run # note"),
            ("Bash", f"python c.py {b}/ai-cu run # note\necho ok # it is"),
        ]

    def check(self, cases, environ, denied):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ, tool=tool), denied, cmd)
                self.assertEqual(g.decide(event(cmd, tool=tool), environ=environ) is not None, denied)

    def test_denied(self):
        self.check(self.denied(), {}, True)

    def test_still_denied(self):
        self.check(self.still_denied(), {}, True)

    def test_allowed(self):
        self.check(self.allowed(), {}, False)

    def test_opt_in(self):
        self.check([("Bash", self.R + " click 1 2 # it's"), ("PowerShell", self.R + " shot <# it's #>")], self.OPT, False)

    def test_segmentations(self):
        segs = g.segmentations("echo a # it's\nx # it's")
        self.assertEqual(segs[0], [("echo a # it's\nx # it's", None)])  # 今の分け方は残る
        self.assertEqual(segs[-1], [("echo a       ", "\n"), ("x       ", None)])
        self.assertEqual(len(g.segmentations("echo a")), 1)
        # 重ねた読み (keep_escaped と comments) でも、コメントの末尾の \ は改行を読み込まない
        self.assertEqual(g._scan("echo # a\\\nb", keep_escaped=True, comments="word"), [("echo     ", "\n"), ("b", None)])
        # "word" は語の途中の # を読まず、"any" は読む
        self.assertEqual(g._scan("a#b;c", comments="word"), [("a#b", ";"), ("c", None)])
        self.assertEqual(g._scan("a#b;c", comments="any"), [("a    ", None)])
        # コメントの外の Unicode の引用符は、コメントの読みでも決められない形
        self.assertIsNone(g._scan("echo \u2019a # b", comments="word"))

    def test_stays_fast(self):
        for part in ("echo a # it's\n", "X=a\\;b #'\n", "<# it's #> "):
            with self.subTest(part=part):
                self.assertTrue(assert_scales_linearly(
                    self, lambda k: g.violation(part * k + self.D + " run a.json", environ={}, tool="Bash"), 3000))


class WordForms(unittest.TestCase):
    """語の途中の引用符・エスケープの字 (`target/debug/"ai-cu.exe"`、`ai\\-cu`、PowerShell の `` ai`-cu ``) を外した語の読みと、
    bash の ANSI-C の引用 ($'…' の中の \\') の読みを足して読み、どれかの読みで起動が見つかれば止める (D-201)。
    今の読みは残すので、直す前に止まる形は止まったまま。外して初めて release のパスになる語は release と読まない。"""

    D = "target/debug/ai-cu.exe"
    R = "target/release/ai-cu.exe"
    OPT = {"AI_CU_MANUAL_CHECK": "1"}

    def denied(self):
        """新しく止まる形 (直す前は通っていた)。"""
        d = self.D
        return [
            ("Bash", 'target/debug/"ai-cu.exe" run a.json'),
            ("Bash", "target/debug/ai\\-cu.exe run a.json"),
            ("Bash", '"target/debug/"ai-cu run a.json'),
            ("PowerShell", "target/debug/ai`-cu.exe run a.json"),
            ("PowerShell", 'target/debug/"ai-cu.exe" run a.json'),
            ("Bash", "$'ai-cu' click 1 2"),
            ("Bash", "bash -c $'ai-cu click 1 2'"),
            ("Bash", 'ca"rgo" run -- click 1 2'),
            ("Bash", 'cargo r"un" -- click 1 2'),
            ("Bash", 'py"thon" c.py ' + d + " mcp"),
            ("Bash", 'python c.py target/debug/"ai-cu.exe" mcp'),
            ("Bash", 'ba"sh" -c "ai-cu click 1 2"'),
            ("Bash", 'X=1 "ai"-cu click 1 2'),
            ("Bash", 'timeout 5 "ai"-cu click 1 2'),
            ("Bash", 'ti"meout" 5 ' + d + " click 1 2"),
            ("Bash", 'en"v" X=1 ' + d + " click 1 2"),
            ("Bash", "X=$'a\\' b' " + d + " run a.json"),
            ("Bash", "X=$'a\\' b' ai-cu run a.json"),
            ("Bash", "X=$'a\\';b' ai-cu run a.json"),
            ("Bash", "X=$'a\\'|b' ai-cu run a.json"),
            ("PowerShell", "Start-Process target/debug/ai`-cu.exe -ArgumentList 'run a.json'"),
            # PowerShell の逆スラッシュのパスとバッククォートのエスケープが重なる形 (bare_tick)
            ("PowerShell", "target\\debug\\ai`-cu.exe run a.json"),
            ("PowerShell", "& .\\target\\debug\\ai`-cu.exe run a.json"),
            ("PowerShell", "Start-Process target\\debug\\ai`-cu.exe -ArgumentList 'run a.json'"),
        ]

    def not_looser(self):
        """緩まないことの固定 (opt-in なしで止まる)。頭の語を外した形に決め直す作りでは、外した形でだけ当たる語が
        後ろの本物の起動を飲み込んで通った。"""
        return [
            ("Bash", 'python c.py target/debug/"ai-cu" --version ' + self.R + " click 1 2"),
            ("Bash", 'timeout 5 "$(pwd)"/x/"ai-cu".exe --help ai-cu click 1 2'),
        ]

    def allowed(self):
        return [
            ("Bash", 'target/debug/"ai-cu.exe" shot'),
            ("Bash", "echo $'it\\'s' && ai-cu shot"),
            ("Bash", "printf $'a\\tb'"),
            ("Bash", "echo $'a\\tb'; ls"),
            ("PowerShell", "target\\release\\ai-cu.exe shot"),
            ("PowerShell", "target\\debug\\ai`-cu.exe shot"),
            ("Bash", 'echo "a"b c'),
            ("Bash", "git -C D:/x log --format='%h %s'"),
        ]

    def opt_in(self):
        """opt-in で通る形 (外す前から release のパスだった語には印を付けない)。"""
        r = self.R
        return [
            ("Bash", "X=$'a\\' b' " + r + " run a.json"),
            ("PowerShell", "target\\release\\ai-cu.exe run a.json"),
            ("Bash", r + ' run "a b.json"'),
            ("Bash", "'" + r + "' run a.json"),
        ]

    def check(self, cases, environ, denied):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ, tool=tool), denied, cmd)
                self.assertEqual(g.decide(event(cmd, tool=tool), environ=environ) is not None, denied)

    def test_denied(self):
        self.check(self.denied(), {}, True)

    def test_not_looser(self):
        self.check(self.not_looser(), {}, True)

    def test_denied_stricter(self):
        # 厳しくなる側: 外して初めて release のパスになる起動は、検証済みのパスと読まない。opt-in があっても止まる
        self.check([("Bash", 'target/release/"ai-cu.exe" click 1 2')], self.OPT, True)
        # 外す前から release のパスでも、置き換えを前に置いたものと別の場所のものは通さない (D-219)
        self.check([
            ("Bash", '"$(pwd)"/' + self.R + " click 1 2"),
            ("Bash", "'D:/my dir'/" + self.R + " click 1 2"),
            ("Bash", 'python docs/manual-check/mcp_client.py "$(pwd)"/' + self.R + " mcp"),
        ], self.OPT, True)

    def test_allowed(self):
        self.check(self.allowed(), {}, False)

    def test_opt_in(self):
        self.check(self.opt_in(), self.OPT, False)
        self.check(self.opt_in()[:1], {}, True)

    def test_readings(self):
        self.assertIn("bare", g._token_readings('a"b"'))
        self.assertIn("bare_esc", g._token_readings("a\\-b"))
        self.assertIn("ansi", g._token_readings("X=$'a' b"))
        self.assertIn("bare_tick", g._token_readings("a`-b"))
        self.assertEqual(g._tokens('target/debug/"ai-cu.exe" run', "bare")[0], "target/debug/ai-cu.exe" + g.BARE)
        self.assertEqual(g._tokens('"$(pwd)"/target/release/ai-cu.exe x', "bare")[0], "$(pwd)/target/release/ai-cu.exe")
        self.assertFalse(g._is_release_path("target/release/ai-cu.exe" + g.BARE))
        self.assertEqual(g._unquote("x" + g.BARE), "x")
        self.assertTrue(g._redirects_to_ai_cu('python c.py x > D:/x/"ai-cu".exe'))

    def test_marks_in_command(self):
        # 読みが内部で使う印の字をコマンドに直に含むなら止める (印を消す読みで、字面の語が別の語に読めるため)
        for mark in (g.BARE, g.FOLDED, g.FOLDED_VAR):
            with self.subTest(mark=hex(ord(mark))):
                self.check([("Bash", "ai-cu --dry-run" + mark + " click 1 2"), ("Bash", "echo a" + mark)], {}, True)

    def test_stays_fast(self):
        for unit in ('X="a"b ', "X=$'a\\' b' ", "X=a`-b "):
            with self.subTest(unit=unit):
                self.assertTrue(assert_scales_linearly(
                    self, lambda k: g.violation(unit * k + self.D + " run a.json", environ={}, tool="Bash"), 8000))


class LoneCarriageReturn(unittest.TestCase):
    """PowerShell は単独の CR (CR LF の CR を除く) を改行と同じに読む (文の切れ目、行のコメントの終わり、バッククォートの
    後ろの継続)。単独の CR を改行に替えた字も読み、どれかで起動が見つかれば止める。道具を問わない (bash では CR は語の字
    なので、Bash と Monitor の形は厳しくなる側の偽陽性)。CR LF の CR は替えない (D-203)。"""

    D = "target/debug/ai-cu.exe run a.json"
    R = "target/release/ai-cu.exe run a.json"
    OPTED = {g.OPT_IN_ENV: "1"}

    def test_denied(self):
        cases = [
            ("PowerShell", "echo a\r" + self.D),
            ("PowerShell", "echo a # it's\r" + self.D + " # it's"),  # 行のコメントは CR で終わる
            ("PowerShell", "echo a\r\r" + self.D),
            ("PowerShell", "echo # it's\rX=a\\;b " + self.D),  # D-200 と D-202 との重なり
            ("PowerShell", "echo a\r" + self.R),  # opt-in が無ければ release も止める
            ("PowerShell", "echo a <# x\r" + self.D + " #>"),  # PowerShell はコメントと読む (偽陽性。LF の形と同じ)
            ("Bash", "echo a\r" + self.D),  # bash は CR を語の字と読む (偽陽性)
            ("Monitor", "echo a\r" + self.D),
            (None, "echo a\r" + self.D),
            ("Bash", 'powershell -Command "echo a\r' + self.D + '"'),  # シェルの中の PowerShell
            # bash はコメントの中の CR を語の字と読み、--dry-run までコメントに入る。止めるのは元の字の読みだけ (元の字も読む)
            ("Bash", self.D + ' #"\r" --dry-run'),
            ("Monitor", self.D + " #'\r' --dry-run"),
        ]
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool=tool), cmd)
        cmd = "echo a\r" + self.D
        self.assertIsNotNone(g.decide(event(cmd, tool="PowerShell"), environ={}))

    def test_allowed(self):
        cases = [
            "echo 'a\r" + self.D + "'",  # 引用符の中の CR は文を分けない
            "echo a <# " + self.D + "\r #>",  # 複数行のコメントの中
            "echo a\rtarget/debug/ai-cu.exe shot --out x.png",
            "echo a\r" + self.D + " --dry-run",
            self.D + " `\r\n--dry-run",  # CR LF の継続 (CR LF の CR は替えない)
            "echo a\r\necho b",
        ]
        for cmd in cases:
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}, tool="PowerShell"), cmd)

    def test_opt_in(self):
        cmd = "echo a\r" + self.R
        self.assertFalse(g.violation(cmd, environ=self.OPTED, tool="PowerShell"), cmd)

    def test_variants(self):
        self.assertEqual(g._cr_variants("a\r\nb"), ["a\r\nb"])
        self.assertEqual(g._cr_variants("a\rb\r\nc"), ["a\rb\r\nc", "a\nb\r\nc"])
        self.assertEqual(g._cr_variants("ab"), ["ab"])


class SubstitutionFamily(unittest.TestCase):
    """D-198 の範囲の外に残した置き換えの族を塞ぐ (D-204)。起動先が置き換えか変数の頭は、中身が ai-cu を名指す置き換え
    (FOLDED_AI) なら ai-cu の起動と読み、ほかは後ろを python の引数と同じに読む。cargo のサブコマンドの位置の変数は
    サブコマンドが決まっていないと読み、`--bin` / `-p` の値の変数は ai-cu かもしれないと読む。ヒアドキュメントの本文を
    空にした字も読む (道具を問わない。D-204 の読みは終わりの語も空にし、D-206 の読みは終わりの行を残す)。"""

    D = "target/debug/ai-cu.exe run a.json"
    P = 'X="$(pwd)/t" '
    OPTED = {g.OPT_IN_ENV: "1"}

    def test_denied(self):
        P, D = self.P, self.D
        cases = [
            # cargo のサブコマンドの位置の変数 (前置の有無で判定をそろえる)
            ("Bash", P + "cargo ${FLAGS} run -- click 1 2"),
            ("Bash", P + 'cargo "${FLAGS}" run -- click 1 2'),
            ("Bash", P + "cargo ${FLAGS} click 1 2"),
            ("Bash", "cargo $FLAGS run -- click 1 2"),
            ("Bash", "cargo $FLAGS build"),  # cargo ${FLAGS} build と同じ扱い (厳しくなる側)
            # --bin / -p の値の変数は ai-cu かもしれない
            ("Bash", "cargo run --bin ${BIN} -- click 1 2"),
            ("Bash", "cargo run --bin=${BIN} -- click 1 2"),
            ("Bash", "cargo run -p ${PKG} -- click 1 2"),
            ("Bash", "cargo run --bin $BIN -- click 1 2"),
            ("Bash", 'cargo run -p "${P}" -- serve --port 80'),  # D-198 では通していた
            # ヒアドキュメントの本文の対にならない引用符
            ("Bash", "git commit -m \"$(cat <<'EOF'\nit's\nEOF\n)\" && " + P + D),
            ("Bash", "cat <<'EOF'\nit's\nEOF\n" + P + D),
            ("Bash", "x=$(cat <<'EOF'\nit's\nEOF\n); " + P + D),
            ("Bash", "cat <<-EOF\n\tit's\n\tEOF\n" + P + D),
            ("Bash", "x=$(cat <<'EOF'\nit's\nEOF); " + P + D),  # 終わりの語に ) が続く行
            ("Monitor", "cat <<'EOF'\nit's\nEOF\n" + P + D),
            ("Bash", "cat <<'EOF'\r\nit's\r\nEOF\r\n" + P + D),  # Git Bash は CR LF の終わりの行も終わりと読む
            ("Bash", "git commit -m \"$(cat <<'EOF'\r\nit's\r\nEOF\r\n)\" && " + P + D),
            # 起動先が置き換えか変数で、後ろに ai-cu のパス (頭は python かもしれない)
            ("Bash", '"$(which python)" c.py target/debug/ai-cu.exe mcp'),
            ("Bash", "$(which python) c.py target/debug/ai-cu.exe mcp"),
            ("Bash", "`which python` c.py target/debug/ai-cu.exe mcp"),
            ("Bash", "$PY c.py target/debug/ai-cu.exe mcp"),
            ("Bash", "${PY} c.py target/debug/ai-cu.exe mcp"),
            ("PowerShell", "& $py c.py target/debug/ai-cu.exe mcp"),
            ("PowerShell", '& "$(which python)" c.py target/debug/ai-cu.exe mcp'),
            ("Bash", 'time "$(which python)" c.py target/debug/ai-cu.exe mcp'),  # 値を取らない launcher の後ろも頭
            ("Bash", "$CP target/debug/ai-cu.exe dist/x"),  # python でない頭も同じに読む (偽陽性)
            ("Bash", '"$(which cp)" c.py target/debug/ai-cu.exe x'),
            ("Bash", '"$PY" "$S" run'),  # python の引数の位置の変数に実入力のサブコマンド (D-198 では通した)
            ("Bash", "$PY $S run"),
            # 頭が波かっこ無しの変数なら、launcher の値の位置でも頭と読む (塞ぐ形と、その偽陽性)
            ("Bash", "timeout $T target/debug/ai-cu.exe run a.json"),
            ("Bash", "timeout $T cp target/debug/ai-cu.exe dist/"),
            ("Bash", "env -C $DIR cp target/debug/ai-cu.exe dist/"),
            # 終わりの語を引用しないヒアドキュメントの本文の置き換えは走る (本文の対にならない引用符の後ろでも)
            ("Bash", "cat <<EOF\nit's\n$(" + P + D + ")\nEOF\n"),
            ("Bash", "cat <<EOF\nit's\n`" + P + D + "`\nEOF\n"),
            ("Bash", "git commit -F - <<EOF\nit's\n$(" + P + D + ")\nEOF\n"),
            # 後ろに閉じない開き (引用符の中や算術の << も) があっても、手前のヒアドキュメントの読みは残す
            ("Bash", "cat <<'A'\nit's\nA\n" + P + D + "\necho 'a << b'"),
            ("Bash", "cat <<'A'\nit's\nA\n" + P + D + "\necho $((1<<x))"),
            ("Bash", "cat <<'A'\nit's\nA\n" + P + D + "\ncat <<'B'\nno end"),
            # 終わりの行の ) の後ろの開き
            ("Bash", "x=$(cat <<'A'\nhi\nA) ; cat <<'B'\nit's\nB\n" + P + D),
            ("Bash", "x=$(cat <<'A'\nhi\nA) && git commit -F - <<'B'\nit's\nB\n" + P + D),
            # --bin の値の語の一部の変数
            ("Bash", "cargo run --bin ai-$X -- click 1 2"),
            ("Bash", "cargo run --bin $B-cu -- click 1 2"),
            # 中身が ai-cu を名指す置き換えが頭か、python の引数
            ("Bash", "$(which ai-cu) run a.json"),
            ("Bash", '"$(which ai-cu)" run a.json'),
            ("Bash", "$(dirname $(which ai-cu)) run a.json"),
            ("Bash", "$(which ai-cu) echo a"),  # 未知のサブコマンド (厳しくなる側)
            ("Bash", 'time "$(which ai-cu)" run a.json'),
            ("Bash", 'python c.py "$(which ai-cu)" click 1 2'),
            ("Bash", "python c.py `which ai-cu` click 1 2"),
            ("Bash", '$PY c.py "$(which ai-cu)" click 1 2'),
            # python の引数の "$(which ai-cu)" の後ろが読み取りでも、さらに後ろの ai-cu の起動を見る (直す前と同じ)
            ("Bash", 'python c.py "$(which ai-cu)" version D:/x/target/debug/ai-cu.exe click 1 2'),
            ("Bash", 'python c.py "$(which ai-cu)" --help target/debug/ai-cu.exe click 1 2'),
            ("Bash", 'python c.py "$(which ai-cu)" schema ai-cu click 1 2'),
            ("Bash", 'python c.py "$(echo ai-cu)" version $AI click 1 2'),
            ("Bash", 'python c.py "$(which ai-cu)" version "${AI}" click 1 2'),
            ("Bash", '"$(which python)" c.py "$(which ai-cu)" version target/debug/ai-cu.exe click 1 2'),
            ("Bash", '$PY c.py "$(which ai-cu)" schema ai-cu click 1 2'),
        ]
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool=tool), cmd)
        self.assertIsNotNone(g.decide(event("$(which ai-cu) run a.json"), environ={}))

    def test_still_denied(self):
        # D-198 の範囲の外 (b) で通ると書いた case の形と、置き換えの閉じの形。直す前から止まる (固定するだけ)
        P, D = self.P, self.D
        for cmd in [
            "case x in a) " + P + D + ";; esac",
            "case $(pwd) in a) " + P + D + ";; esac",
            'echo "$(cat <<EOF\nhi\nEOF\n)" ; ' + D,
            'echo "\\`" ; ' + P + D,
        ]:
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool="Bash"), cmd)

    def test_allowed(self):
        cases = [
            "$(which npm) run build",  # 中身が ai-cu を名指さない置き換え (D-198 のまま)
            '"$(which ai-cu)" shot --out x.png',
            "${AI_CU_EXE} shot",
            '"$(which python)" c.py',
            "$PY scripts/verify.py --ignored",
            'X="$(pwd)/t" cargo build',
            "cargo run --bin ${BIN} -- --dry-run click 1 2",
            "cargo run --bin fixture -- click 1 2",
            "git commit -m \"$(cat <<'EOF'\nit's ai-cu\nEOF\n)\"",
            "cat <<'EOF'\nit's\nEOF\necho ok",
            "cat <<EOF\nit's ai-cu run\nEOF\necho ok",  # 引用しない本文も、置き換えでない字は文章
            "git commit -F - <<EOF\nit's \"done\" with ai-cu run\nEOF\n",
            "cat <<'EOF'\nit's\n$(" + self.P + self.D + ")\nEOF\n",  # 引用した終わりの語なら本文は走らない
            'echo "$(ls target/debug/ai-cu.exe)" run',
            'python c.py "$(which ai-cu)" shot',
            # 頭でない置き換えと変数 (launcher の値、代入の左辺) の後ろは python の引数と読まない
            "timeout ${T} cp target/debug/ai-cu.exe dist/",
            'env -C "$(pwd)" cp target/debug/ai-cu.exe dist/',
            'env -C "$(cygpath -u C:/src/ai-cu)" git status',
            # 中身の語の basename が ai-cu でなければ、ai-cu を名指すと読まない
            '"$(cygpath C:/src/ai-cu/scripts/x.sh)" a',
        ]
        for cmd in cases:
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}, tool="Bash"), cmd)
        cmd = "$r = Copy-Item target/debug/ai-cu.exe dist"
        self.assertFalse(g.violation(cmd, environ={}, tool="PowerShell"), cmd)

    def test_opt_in(self):
        cmd = "$PY docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp"
        self.assertFalse(g.violation(cmd, environ=self.OPTED, tool="Bash"), cmd)
        self.assertTrue(g.violation(cmd, environ={}, tool="Bash"), cmd)
        cmd = "$PY docs/manual-check/mcp_client.py target/debug/ai-cu.exe mcp"
        self.assertTrue(g.violation(cmd, environ=self.OPTED, tool="Bash"), cmd)

    def test_marks(self):
        # 中身が ai-cu を名指す $( ) とバッククォートだけが FOLDED_AI。${ } は名前によらず FOLDED_VAR (引数を切らない)
        self.assertEqual(g._fold_substitutions("$(which ai-cu) x", "Bash")[0], g.FOLDED_AI + " x")
        self.assertEqual(g._fold_substitutions("`which ai-cu` x", "Bash")[0], g.FOLDED_AI + " x")
        self.assertEqual(g._fold_substitutions("$(dirname $(which ai-cu))", "Bash")[0], g.FOLDED_AI)
        self.assertEqual(g._fold_substitutions("$(which npm) x", "Bash")[0], g.FOLDED + " x")
        self.assertEqual(g._fold_substitutions("$(cygpath C:/src/ai-cu/x.sh) x", "Bash")[0], g.FOLDED_UNK + " x")  # D-206
        self.assertEqual(g._fold_substitutions("${AI_CU_CONFIG} x", "Bash")[0], g.FOLDED_VAR + " x")
        self.assertEqual(g._before_mark(["--config", g.FOLDED_VAR, "shot"]), ["--config", g.FOLDED_VAR, "shot"])
        self.assertEqual(g._before_mark(["--config", g.FOLDED_AI, "shot"]), ["--config"])

    def test_heredoc_variants(self):
        self.assertEqual(g._heredoc_variants("echo a"), ["echo a"])
        # 読む文字列は、元の字と、D-206 の読み (_heredoc_texts) と D-204 の読み (legacy) を足したもの
        text = "cat <<'EOF'\nit's\nEOF\necho b"
        self.assertEqual(g._heredoc_variants(text), [text, "cat <<'EOF'\n\nEOF\necho b", "cat <<'EOF'\n\n\necho b"])
        t = g._heredoc_texts
        # D-206 の読み: (本文の行を空にした字, 引用しない本文から引用符を除いた字)。終わりの行は残す (空にした字をもう一度
        # 読んでも同じ字。置き換えの中身の読みのため)
        self.assertEqual(t(text), ("cat <<'EOF'\n\nEOF\necho b",) * 2)
        self.assertEqual(t("x=$(cat <<EOF\nit's\nEOF)"), ("x=$(cat <<EOF\n\nEOF)", "x=$(cat <<EOF\nits\nEOF)"))
        self.assertEqual(t("cat <<-EOF\n\tit's\n\tEOF\necho b"), ("cat <<-EOF\n\n\tEOF\necho b", "cat <<-EOF\n\tits\n\tEOF\necho b"))
        self.assertEqual(t("cat <<A <<'B'\na\"\nA\nb'\nB\necho c"), ("cat <<A <<'B'\n\nA\n\nB\necho c", "cat <<A <<'B'\na\nA\n\nB\necho c"))
        self.assertEqual(t("cat <<EOF\r\nit's\r\nEOF\r\necho b"), ("cat <<EOF\r\n\nEOF\r\necho b", "cat <<EOF\r\nits\r\nEOF\r\necho b"))  # CR LF
        # 終わりの行が無い開きは文字列の終わりまでを本文と読む
        self.assertEqual(t("cat <<EOF\nit's"), ("cat <<EOF\n", "cat <<EOF\nits"))
        # 開きの後ろの語が閉じない引用符 ('a << b') なら開きと読まない (bash も語にしない)。D-204 の読みは開きと読む
        text = "cat <<'A'\nit's\nA\necho 'a << b'\nc"
        self.assertEqual(t(text), ("cat <<'A'\n\nA\necho 'a << b'\nc",) * 2)
        self.assertEqual(t(text, legacy=True)[0], "cat <<'A'\n\n\necho 'a << b'\n")
        # 終わりの行の ) の後ろの開きも読む
        text = "x=$(cat <<'A'\nhi\nA) ; cat <<'B'\nit's\nB\nc"
        self.assertEqual(t(text), ("x=$(cat <<'A'\n\nA) ; cat <<'B'\n\nB\nc",) * 2)
        self.assertEqual(g._heredoc_variants("cat <<<x\nb"), ["cat <<<x\nb"])  # ヒアストリング
        # 終わりの語は bash と同じく引用符とエスケープを外して読む (D-206)
        for opener, end in (('E"OF"', "EOF"), ("'E O'", "E O"), ("\"E\"'OF'", "EOF"), ("E\\OF", "EOF")):
            with self.subTest(opener=opener):
                self.assertEqual(t("cat <<" + opener + "\nit's\n" + end + "\nc"), ("cat <<" + opener + "\n\n" + end + "\nc",) * 2)
        # 引用符かエスケープを含む終わりの語は、開きと終わりの行の語をその字を除いた語に書き換える (その字で段の走査が
        # 閉じを見失わないように。書き換えた字をもう一度読んでも同じ字になる)
        for text, want in (
            ("cat <<E\\'\nx\nE'\nc", "cat <<E\n\nE\nc"),
            ("cat <<\"E'\"\nx\nE'\nc", "cat <<E\n\nE\nc"),
            ("cat <<\"E\\\"F\"\nit's\nE\"F\nc", "cat <<EF\n\nEF\nc"),  # \" は閉じでない (終わりの語は E"F)
            ("cat <<-'E'\"'\" x\n\tit's\n\tE'\nc", "cat <<-E x\n\n\tE\nc"),
        ):
            with self.subTest(text=text):
                self.assertEqual(t(text), (want,) * 2)
                self.assertEqual(t(want), (want,) * 2)

    def test_stays_fast(self):
        # 1・2 つ目の n は、小さい方が下限 (SMALL_FLOOR) を十分に超える大きさ (D-205)
        for make, n in (
            (lambda k: "$PY c.py " + "$A " * k + self.D, 80000),
            (lambda k: "cat <<'EOF'\n" + "it's\n" * k + "EOF\n" + self.P + self.D, 6000),
            (lambda k: "cat <<EOF\n" + "it's $(x)\n" * k + "EOF\n" + self.P + self.D, 3000),
        ):
            with self.subTest(head=make(1)[:12]):
                self.assertTrue(assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n))


class OuterSubstitutions(unittest.TestCase):
    """D-204 の範囲の外に残した形を塞ぐ (D-206)。出力が字面で決まらない置き換え (FOLDED_UNK) は起動先の位置で変数と同じに
    読み、名前を引くだけの置き換え (`$(which cargo)`) は引いた名前に畳んだ字も読む。timeout の時間と launcher の値の後ろも
    起動先の位置と読む。ヒアドキュメントの終わりの語は引用符とエスケープを外して読み、置き換えの中のヒアドキュメントは
    本文の行を空にした字を読む。PowerShell のヒアストリングの本文の行を空にした字も読む (道具を問わない)。"""

    D = "target/debug/ai-cu.exe run a.json"
    P = 'X="$(pwd)/t" '
    OPTED = {g.OPT_IN_ENV: "1"}

    def test_denied(self):
        P, D = self.P, self.D
        cases = [
            # (a) 出力が字面で決まらない置き換えが起動先
            ("Bash", "$(which $X) run a.json"),
            ("Bash", '"$(which $X)" click 1 2'),
            ("Bash", "$(cat exe.txt) run a.json"),
            ("Bash", "`cat exe.txt` run a.json"),
            ("Bash", "$(command npm) run a.json"),  # command に -v が無ければ引くのでなく走らせる
            ("Bash", "$(command cat -v) run a.json"),  # 名前の後ろの -v は前置きでない (cat -v を走らせる)
            # 名前を引く置き換えと出力が決まらないものが 1 語に並ぶ (which は見つからない名前に何も出さない)
            ("Bash", "\"$(which zz)$(cat exe.txt)\" run a.json"),
            ("Bash", "${X}$(which zz) run a.json"),
            # 頭の位置の置き換えが、最後でない読み飛ばした語でも頭として読む
            ("Bash", "$(which cargo) time $(which ai-cu) $(cat x) echo"),
            # (a) 名前を引くだけの置き換えは、引いた名前の起動と読む
            ("Bash", "$(which cargo) run -- click 1 2"),
            ("Bash", '$(which bash) -c "' + D + '"'),
            ("Bash", '"$(command -v bash)" -c "' + D + '"'),
            ("Bash", '$(type -P bash) -c "' + D + '"'),
            # (b) timeout の時間と launcher の値の後ろの置き換えか波かっこの変数も起動先
            ("Bash", 'timeout 5 "$(which python)" c.py target/debug/ai-cu.exe mcp'),
            ("Bash", "timeout 5 ${PY} c.py target/debug/ai-cu.exe mcp"),
            ("Bash", 'timeout -s KILL 5 "$(which python)" c.py target/debug/ai-cu.exe mcp'),
            ("Bash", 'nice -n 5 "$(which python)" c.py target/debug/ai-cu.exe mcp'),
            ("Bash", 'env -u A "$(which python)" c.py target/debug/ai-cu.exe mcp'),
            ("Bash", "env -u A " + D),  # env -u の値を起動先と読んでいた (D-206)
            ("Bash", "env -C dist " + D),
            ("Bash", "env -i " + D),  # env の -i、xargs の -i、sudo の -s は値を取らない
            ("Bash", 'env -i "$(which python)" c.py target/debug/ai-cu.exe mcp'),
            ("Bash", "xargs -i " + D),
            ("Bash", "sudo -s " + D),
            ("Bash", "sudo -n " + D),
            ("Bash", "sudo -P " + D),
            # (c) ヒアドキュメントの終わりの語の引用
            ("Bash", "cat <<'E O'\nit's\nE O\n" + P + D),
            ("Bash", "cat <<\"E\"'OF'\nit's\nEOF\n" + P + D),
            ("Bash", "git commit -m \"$(cat <<'E O'\nit's\nE O\n)\" && " + P + D),
            # 終わりの語が引用符を含む (終わりの行の引用符で段の走査が閉じを見失わないように、その行を空にして読む)
            ("Bash", "cat <<\"E'\"\nx\nE'\n" + P + D),
            ("Bash", "cat <<E\\'\nx\nE'\n" + P + D),
            ("Bash", "cat <<\"E\\\"F\"\nit's\nE\"F\n" + P + D),  # 二重引用符の中の \" は閉じでない (終わりの語は E"F)
            # (d) ヒアドキュメントを含む置き換えの中の、本文の後ろの起動
            ("Bash", 'echo "$(cat <<EOF\nhi\nEOF\n; ' + D + ')"'),
            ("Bash", "echo \"$(cat <<'EOF'\nit's\nEOF\n; " + D + ')"'),
            ("Bash", 'echo "$(cat <<EOF\nhi\nEOF\n; ' + P + D + ')"'),
            ("Bash", "echo \"$(cat <<\"E\\\"F\"\nit's\nE\"F\n" + P + D + ')"'),  # 書き換えた字をもう一度読む
            # (e) PowerShell のヒアストリングの本文の対にならない引用符
            ("PowerShell", "$m = @'\nit's\n'@\n" + P + D),
            ("PowerShell", "git commit -m @'\nit's\n'@; " + P + D),
            ("PowerShell", "$m = @'\nit's\n  '@\n" + P + D),  # 頭に空白のある終わり (版で読みが違う)
            ("Bash", "$m = @'\nit's\n'@\n" + P + D),  # 道具を問わない
            # 値の無い末尾の launcher のオプションで読みが例外になり、hook が黙って通していた (D-206。env -u は直す前は
            # 例外にならなかったが、LAUNCHER_NAME_OPTS を足した後は返り値を抑えないと例外になる)
            ("Bash", D + "; timeout -s"),
            ("Bash", D + "; env -u"),
            ("PowerShell", D + "; nice -n"),
        ]
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool=tool), cmd)
        self.assertIsNotNone(g.decide(event("$(cat exe.txt) run a.json"), environ={}))

    def test_still_denied(self):
        # 引用しない変数を launcher の値の位置でも起動先と読む D-204 の読みは残す (空なら後ろの語が値になる)
        for cmd in [
            "env -C $DIR cp target/debug/ai-cu.exe dist/",
            "env -u $V target/debug/ai-cu.exe run a.json",
            "timeout $T cp target/debug/ai-cu.exe dist/",
            "env -C $(cat d) cp target/debug/ai-cu.exe dist/",  # 引用しない置き換えの値も同じ (空にもなる)
            "env -C $(cat d) x target/debug/ai-cu.exe run a.json",
            "env -C $D/target/debug/ai-cu.exe run a.json",  # 値が変数を含むだけでも複数の語になりうる
        ]:
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool="Bash"), cmd)

    def test_allowed(self):
        cases = [
            ("Bash", "$(which npm) run build"),  # 名前を引くだけで、引いた名前が ai-cu でも読む頭でもない
            ("Bash", "$(command -v npm) run build"),
            ("Bash", '"$(which python)" c.py'),
            ("Bash", '$(which bash) -c "echo hi"'),
            ("Bash", "$(which cargo) build"),
            ("Bash", "$(cat exe.txt) shot"),  # 出力が決まらない頭でも、後ろが実入力のサブコマンドでなければ通す
            ("Bash", "$(git rev-parse --show-toplevel)/scripts/x.sh run"),  # 置き換えだけの語でない
            ("Bash", 'nice -n 5 "$(which python)" c.py'),
            ("Bash", "env -u A cp target/debug/ai-cu.exe dist/"),
            ("Bash", "timeout ${T} cp target/debug/ai-cu.exe dist/"),
            ("Bash", 'env -C "$(pwd)" cp target/debug/ai-cu.exe dist/'),
            ("Bash", "git commit -m \"$(cat <<'EOF'\nfix: ai-cu run\nEOF\n)\""),
            ("Bash", 'echo "$(cat <<EOF\nhi\nEOF\n)"'),
            ("Bash", "cat <<'E O'\nit's ai-cu run\nE O\necho ok"),
            ("PowerShell", "git commit -m @'\nit's ai-cu run\n'@"),
            ("PowerShell", '$m = @"\nit\'s done\n"@'),
        ]
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}, tool=tool), cmd)

    def test_opt_in(self):
        cmd = 'timeout 5 "$(which python)" docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp'
        self.assertFalse(g.violation(cmd, environ=self.OPTED, tool="Bash"), cmd)
        self.assertTrue(g.violation(cmd, environ={}, tool="Bash"), cmd)

    def test_marks(self):
        # 名前を引くだけの置き換えは FOLDED (names なら引いた名前)。ほかの $( ) とバッククォートは FOLDED_UNK
        for body, name in (
            ("which npm", "npm"), ("where.exe npm", "npm"), ("command -v npm", "npm"), ("type -P npm", "npm"),
            ("Get-Command npm", "npm"), ('which "npm"', "npm"),
        ):
            with self.subTest(body=body):
                self.assertEqual(g._lookup_name(body), name)
                self.assertEqual(g._fold_substitutions("$(" + body + ") x", "Bash")[0], g.FOLDED + " x")
                self.assertEqual(g._fold_substitutions("$(" + body + ") x", "Bash", names=True)[0], name + " x")
        for body in (
            "which $X", "which a b", "which -a npm", "command npm", "type npm", "cat exe.txt", "pwd", "which n*",
            "command cat -v", "type npm -P",  # 前置きは名前の前でだけ読む
        ):
            with self.subTest(body=body):
                self.assertIsNone(g._lookup_name(body))
                self.assertEqual(g._fold_substitutions("$(" + body + ") x", "Bash")[0], g.FOLDED_UNK + " x")
        self.assertEqual(g._before_mark(["--config", g.FOLDED_UNK, "shot"]), ["--config"])  # 引数の切れ目

    def test_head_position(self):
        for toks, j, want in (
            (["timeout", "5", "X"], 2, True),
            (["timeout", "-s", "KILL", "5", "X"], 4, True),
            (["timeout", "X"], 1, False),  # 時間
            (["nice", "-n", "5", "X"], 3, True),
            (["env", "-u", "A", "X"], 3, True),
            (["env", "-C", "X", "cp"], 2, False),  # 値
            (["env", "-C", "$D", "X"], 3, False),  # 引用しない変数の値はオプションと読まない (その変数が起動先)
            (["A=1", "time", "X"], 2, True),
            (["cp", "X"], 1, False),
            (["X", "=", "Y"], 0, False),
        ):
            with self.subTest(toks=toks):
                self.assertEqual(g._head_position(toks, j), want)

    def test_herestring_variants(self):
        self.assertEqual(g._herestring_variants("echo a"), ["echo a"])
        text = "$m = @'\nit's\n'@\nc"
        self.assertEqual(g._herestring_variants(text), [text, "$m = @'\n\n'@\nc"])
        text = '$m = @"\nit"s $(x)\n"@\nc'  # @" の本文は $( ) が走るので、引用符を除いた字も読む
        self.assertEqual(g._herestring_variants(text), [text, '$m = @"\n\n"@\nc', '$m = @"\nits $(x)\n"@\nc'])
        text = "$m = @'\nit's\n  '@\nc\n'@\nd"  # 頭に空白のある終わりは、終わりと読む字と読まない字の両方
        self.assertEqual(g._herestring_variants(text), [text, "$m = @'\n\n\n\n'@\nd", "$m = @'\n\n  '@\nc\n'@\nd"])
        self.assertEqual(g._herestring_variants("a @' b\nc"), ["a @' b\nc"])  # 行の最後でない @' は開きでない

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "$(which npm) " * k + self.D, 8000),
            (lambda k: "timeout 5 " * k + '"$(which python)" c.py ' + self.D, 2000),
            (lambda k: "$m = @'\n" + "it's\n" * k + "'@\n" + self.P + self.D, 6000),
            (lambda k: 'echo "$(cat <<EOF\n' + "hi\n" * k + "EOF\n; " + self.D + ')"', 16000),
        ):
            with self.subTest(head=make(1)[:12]):
                self.assertTrue(assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n))


class EvalLaunchers(unittest.TestCase):
    """引数をコマンドとして読み直す頭と前置きを読む (D-207)。eval はシェルと同じに中身を読み、`.`・`source` とパスで書いた
    launcher は launcher と読む。シェルの中身は値を取るオプションの後ろの中身の旗からも読む。安全な印は最初の `--`
    より前だけ数える。PowerShell の start (Start-Process の別名) は包み、xargs は標準入力が足す語でサブコマンドが
    決まるかを見る。"""

    D = "target/debug/ai-cu.exe click 1 2"
    W = "target\\debug\\ai-cu.exe click 1 2"
    EXE = "target/debug/ai-cu.exe"
    OPTED = {g.OPT_IN_ENV: "1"}

    @staticmethod
    def enc(cmd):
        return base64.b64encode(cmd.encode("utf-16-le")).decode("ascii")

    def check(self, cases, denied, environ=None):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ or {}, tool=tool), denied, cmd)

    def test_denied(self):
        D, W, E = self.D, self.W, self.EXE
        self.check([
            # eval はシェルと同じに中身を読む。シェルの中身の前の -- と - も読み飛ばす
            ("Bash", "eval " + D),
            ("Bash", "eval '" + D + "'"),
            ("Bash", 'eval "' + D + '"'),
            ("Bash", "command eval '" + D + "'"),
            ("Bash", 'eval "$X click 1 2"'),
            ("Bash", "eval eval eval eval " + D),  # 続く eval は 1 つと同じ (深さの上限で読み落とさない)
            ("Bash", "bash -c -- '" + D + "'"),
            ("Bash", "sh -c - '" + D + "'"),
            # 値を取るシェルのオプションが中身の旗より前にある
            ("Bash", "bash -o pipefail -c '" + D + "'"),
            ("Bash", "bash -O extglob -c '" + D + "'"),
            ("PowerShell", "pwsh -ExecutionPolicy Bypass -Command '" + W + "'"),
            ("PowerShell", 'powershell -NoProfile -ExecutionPolicy Bypass -Command "' + W + '"'),
            # Git Bash の cmd //c
            ("Bash", "cmd //c " + D),
            # `.` と source は次の語を頭と読む (PowerShell の `. <exe>` は exe を走らせる)
            ("PowerShell", ". " + W),
            ("Bash", "source " + D),
            # 安全な印は -- より前だけ (`type -- --dry-run` は文字 --dry-run を打つ)
            ("Bash", E + " type -- --dry-run"),
            ("Bash", E + " click 1 2 -- --help"),
            # パスで書いた launcher も basename で読む
            ("Bash", "/usr/bin/env " + D),
            ("Bash", "/usr/bin/time " + D),
            # eval は _is_known_head に入れない (launcher の後ろの目印つきの語の後ろの時間の語を中身と読まない)
            ("Bash", 'timeout "$(pwd)/eval" 5 ' + D),
            ("Bash", 'timeout "$(pwd)/eval" -k 5 ' + D),
            ("Bash", 'nice "$(pwd)/eval" 5 ' + D),
            # PowerShell の start は Start-Process の別名 (本文に ai-cu があれば、読み取りでも止まる)
            ("PowerShell", 'start target\\debug\\ai-cu.exe -ArgumentList "click 100 200"'),
            ("PowerShell", "start target\\debug\\ai-cu.exe -Args 'click 1 2'"),
            ("PowerShell", 'start "" ' + E.replace("/", "\\") + " shot"),
            ("Bash", "scripts/start x ai-cu"),  # basename が start の道具も start と同じ
            # xargs は標準入力の語を足す: 字面にサブコマンドが無ければ止める
            ("Bash", "echo 'click 1 2' | xargs " + E),
            ("Bash", "printf click | xargs -0 " + E),
            ("Bash", "echo x | xargs cargo run --"),
            ("Bash", "echo x | xargs python c.py " + E),
            ("Bash", "echo x | xargs " + E + " config"),
            ("Bash", 'echo click | xargs "$(which ai-cu)"'),  # 前置きの置き換えだけの語の起動も
            ("Bash", "echo click | xargs `which ai-cu`"),
            # xargs の後ろの cmd /c・pwsh -Command・wsl は足された語をコマンドラインに繋ぐ
            ("Bash", "echo click | xargs cmd /c " + E.replace("/", "\\")),
            ("Bash", "echo click | xargs pwsh -Command " + E),
            ("Bash", "echo click | xargs wsl " + E),
            # 起動先が変数か出力の決まらない置き換え
            ("Bash", "echo click | xargs $X"),
            ("Bash", 'echo click | xargs "${EXE}"'),
            ("Bash", "echo click | xargs $(cat exe.txt)"),
            ("Bash", "echo 1 2 | xargs $X click"),  # 字面の click は今までどおり止まる
            # find の -exec の後ろ
            ("Bash", "find . -name a.json -exec " + E + " run {} \\;"),
            ("Bash", "find . -name a.json -exec " + E + " run {} +"),
            ("Bash", "find . -execdir " + D + " \\;"),
            ("Bash", "find . -exec " + E + " {} \\;"),
            ("Bash", "find . -ok " + E + " run {} \\;"),
            ("Bash", "find . -exec echo {} \\; -exec " + D + " \\;"),  # {} の開きで段が切れても、後ろの -exec を読む
            # find -exec の {} は元の字の開きの読み (D-194) で、読み取りでも止まる (厳しくなる側。{} を使わない形は通る)
            ("Bash", "find . -name x -exec " + E + " shot {} \\;"),
            ("Bash", "find . -name '*.json' -exec " + E + " validate {} +"),
            # env の -S の値
            ("Bash", "env -S '" + D + "'"),
            ("Bash", "env --split-string='" + D + "'"),
            ("Bash", "env '-S" + D + "'"),
            ("Bash", "env -i -S '" + D + "'"),
            ("Bash", "env -iS '" + D + "'"),  # 値を取らないオプションを繋いだ塊
            ("Bash", "env -vS'" + D + "'"),
            ("Bash", "/usr/bin/env -S '" + D + "'"),
            ("Bash", "echo click | xargs env -S 'X=1 " + E + "'"),  # env -S の読み直しの起動も xargs の判定に入る
            # xargs の置き換えの字はサブコマンドにも安全な印にもなりうる
            ("Bash", "echo click | xargs -I SHOT " + E + " SHOT 1 2"),
            ("Bash", "echo click | xargs -ISHOT " + E + " SHOT"),
            ("Bash", "echo click | xargs -0I SHOT " + E + " SHOT"),
            ("Bash", "echo click | xargs --replace=SHOT " + E + " SHOT"),
            ("Bash", "echo click | xargs -J SHOT " + E + " SHOT"),
            ("Bash", "echo 'click 1 2' | xargs -I --dry-run " + E + " --dry-run"),
            # xargs だけで値を取るオプション (値を起動先と読まない)
            ("Bash", "echo 1 | xargs -E x " + E + " click"),
            ("Bash", "echo 1 | xargs -L 1 " + E + " click"),
            ("Bash", "echo 1 | xargs --max-args 1 " + E + " click"),
            ("Bash", "echo click | xargs -E x " + E),
            # env -S の値の中の区切りのエスケープと ${ }
            ("Bash", "env -S '" + E + "\\_click\\_1\\_2'"),
            ("Bash", "env -S '" + E + "\\tclick 1 2'"),
            ("Bash", "env -S '${X} " + E + "'"),
            # -exec の後ろの単独の { と } で段が切れても、後ろの -exec を読む
            ("Bash", "find . -exec echo { \\; -exec " + D + " \\;"),
            ("Bash", "find . -exec echo } \\; -exec " + D + " \\;"),
            # `{} +` の終わりの後ろの -exec も読む
            ("Bash", "find . -exec echo {} + -exec " + D + " \\;"),
            ("Bash", "find . -exec echo {} + -o -exec " + D + " +"),
            ("Bash", "find . -exec " + E + " --config _ + click 1 2 \\;"),  # 字面の `_ +` は終わりでない
            # 見つけたファイルそのものの起動
            ("Bash", "find target -name ai-cu.exe -exec {} click 1 2 \\;"),
            ("Bash", "find target/debug/ai-cu.exe -execdir '{}' click 1 2 ';'"),
            # env -S の値の頭の env のオプションと、長い形の省略
            ("Bash", "env -S '-i " + D + "'"),
            ("Bash", "env -S '-u A " + D + "'"),
            ("Bash", "env -S '--ignore-environment " + D + "'"),
            ("Bash", "env --split='" + D + "'"),
            ("Bash", "env --split '" + D + "'"),
            # 値を取らない sudo -E の後ろの起動先は読む
            ("Bash", "sudo -E " + D),
            # 読む頭を足しても、launcher の後ろの目印つきの語の読み飛ばし (_is_known_head) は変えない
            ("Bash", 'timeout "$(pwd)/node" ' + D),
            ("Bash", 'timeout "$(pwd)/find" ' + D),
            ("Bash", 'timeout "$(pwd)/uv" ' + D),
            ("Bash", 'time "$(pwd)/uv" run ' + D),  # 目印つきの語は段の頭になり、basename で新しい頭の分岐に入る
            # 後ろからコマンドを走らせる道具
            ("Bash", "uv run " + D),
            ("Bash", "uv run --with x " + D),
            ("Bash", "poetry run " + D),
            ("Bash", "conda run -n e " + D),
            ("Bash", "npx " + D),
            ("Bash", "pnpm exec " + D),
            ("Bash", "uv run cargo run -- click 1 2"),
            ("Bash", "uv --directory . run " + D),  # 下位コマンドの前の値つきのオプション
            ("Bash", "npm --prefix x exec " + D),
            ("Bash", "npm x " + D),  # npm exec の別名
            ("PowerShell", "wt " + W),
            ("PowerShell", "wt -w 0 nt " + W),
            ("Bash", "uv run cp " + E + " dist/"),  # ai-cu のパスはどこにあっても起動と読む (厳しくなる側)
            ("Bash", "pnpm exec cp " + E + " dist/"),
            # コードの文字列の実行器 (本文に ai-cu の名前があれば止める。読み取りの文字列も)
            ("Bash", "node -e \"require('child_process').execSync('" + D + "')\""),
            ("Bash", "perl -e 'system(\"" + D + "\")'"),
            ("Bash", "python -c \"import os; os.system('" + D + "')\""),
            ("Bash", "node -e \"console.log('ai-cu')\""),
            # 短いオプションの塊と --eval= の形
            ("Bash", "node -pe \"require('child_process').execSync('" + D + "')\""),
            ("Bash", "node --eval=\"require('child_process').execSync('" + D + "')\""),
            ("Bash", "perl -le 'system(\"" + D + "\")'"),
            ("Bash", "python -Ic \"import os; os.system('" + D + "')\""),
            # 値を取る字の後ろの字は値 (塊を getopt の順に読む)。値の後ろの -c / -e は見る
            ("Bash", "python -Wignore -c \"import os; os.system('" + D + "')\""),
            ("Bash", "node -r x -e \"x('" + D + "')\""),
            ("Bash", "node --require x -e \"x('" + D + "')\""),
            # 道具の後ろのコードの実行器も読む頭 (_reads_command)
            ("Bash", "uv run node -e \"require('child_process').execSync('ai-cu click 1 2')\""),
            # 値の表は実行器ごと (perl・ruby の -W は値を取らない。php -d・ruby -I・node -C は値を取る)
            ("Bash", "perl -W -e 'system(\"" + D + "\")'"),
            ("Bash", "ruby -W -e 'system(\"" + D + "\")'"),
            ("Bash", "ruby -I lib -e 'system(\"" + D + "\")'"),
            ("Bash", "php -d x=1 -r 'system(\"" + D + "\");'"),
            ("Bash", "node -C dev -e \"require('child_process').execSync('" + D + "')\""),
            # 標準入力のスクリプト `-` で例外にならない (例外で通すと後ろの段の起動まで通る)
            ("Bash", "python - && " + D),
            ("Bash", "node - ; " + D),
            # -EncodedCommand (省略も)。戻せない値は止める
            ("PowerShell", "pwsh -EncodedCommand " + self.enc(W)),
            ("PowerShell", "pwsh -enc " + self.enc(W)),
            ("PowerShell", "powershell -e " + self.enc(W)),
            ("PowerShell", "powershell -ec " + self.enc(W)),
            ("Bash", "pwsh -NoProfile -enc " + self.enc(W)),
            ("PowerShell", "pwsh -enc ###"),
            ("PowerShell", "pwsh b.ps1 -e prod"),  # 位置で渡すスクリプトの引数の -e も読む (厳しくなる側)
            ("PowerShell", "pwsh --enc " + self.enc(W)),  # PowerShell は - を 2 つ重ねた形も受ける
            ("PowerShell", "pwsh \u2013enc " + self.enc(W)),
            # 深さの上限の -EncodedCommand は中身を読めないので止める
            ("Bash", "bash -c \"bash -c 'pwsh -enc " + self.enc("echo hi") + "'\""),
            # 道具の後ろの launcher と、コマンドの行を 1 語で渡す形
            ("Bash", "uv run env -S '" + D + "'"),
            ("Bash", "uv run timeout 5 env -S '" + D + "'"),
            ("Bash", "uv run env -S ai-cu\\_click\\_1\\_2"),  # 空白の無い値は launcher からの読み直しだけが拾う
            ("Bash", "npx timeout 5 env -S ai-cu\\_click"),
            ("Bash", "uv run --with sudo -u cargo run -- click 1 2"),  # 値の語の launcher の後ろも読み落とさない
            ("Bash", "npm exec -c '" + D + "'"),
            ("Bash", "yarn exec 'ai-cu click 1 2'"),
            # xargs の長い形の省略
            ("Bash", "echo click | xargs --repl=SHOT " + E + " SHOT"),
            ("Bash", "echo 1 | xargs --delim x " + E + " click"),
            # 見つけたファイルをパスつきで起動する形
            ("Bash", "find target -name ai-cu.exe -execdir ./{} click 1 2 \\;"),
        ], True)
        self.assertIsNotNone(g.decide(event("eval " + D), environ={}))

    def test_xargs_replace_opted_in(self):
        # release のパスでも、置き換えの字のある xargs の起動は止める (読み取りの字が click に替わりうる)
        self.check([
            ("Bash", "echo click | xargs -I SHOT target/release/ai-cu.exe SHOT"),
            ("Bash", "echo click | xargs -0I SHOT target/release/ai-cu.exe SHOT"),
        ], True, self.OPTED)

    def test_still_denied_opted_in(self):
        self.check([
            # release のパスでも、標準入力でサブコマンドが決まる xargs は止める (config set になりうる)
            ("Bash", "echo shot | xargs target/release/ai-cu.exe"),
            # start の段は、release の読み取りでも止める (D-051 の止めたままの形)
            ("PowerShell", 'start target\\release\\ai-cu.exe -ArgumentList "shot"'),
            # コードの文字列の実行器の段も、release の読み取りでも止める
            ("Bash", "node -e \"require('child_process').execSync('target/release/ai-cu.exe shot')\""),
        ], True, self.OPTED)

    def test_allowed_opted_in(self):
        # 手動確認の MCP の客 (D-055) の形: -W の値の字 (c を含む) を -c と読まない
        self.check([
            ("Bash", "python -Wignore::ResourceWarning docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp"),
            ("Bash", "python -X utf8 docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp"),
        ], False, self.OPTED)

    def test_allowed(self):
        E = self.EXE
        self.check([
            ("Bash", "eval echo hi"),
            ("Bash", 'eval "$(ssh-agent -s)"'),
            ("PowerShell", ". ./profile.ps1"),
            ("Bash", "source .venv/bin/activate && " + E + " shot"),
            ("Bash", "bash -lc 'echo hi'"),
            ("Bash", E + " click --dry-run 1 2"),
            ("Bash", E + " --dry-run type -- x"),
            ("Bash", "/usr/bin/env python3 x.py"),
            ("PowerShell", "start notepad"),
            ("Bash", "echo x | xargs " + E + " shot"),
            ("Bash", "git ls-files | xargs grep foo"),
            ("Bash", "echo x | xargs " + E + " --dry-run"),
            ("Bash", "xargs bash -c '" + E + " shot'"),  # 足した語はシェルの中身に入らない
            ("Bash", "env -u start " + E + " shot"),  # launcher の値の語は前置きの launcher でない
            ("Bash", "echo x | xargs $X shot"),
            ("Bash", "echo x | xargs $X --dry-run"),
            ("Bash", "git ls-files | xargs $(which wc)"),  # 字面の名前を引くだけの置き換え
            ("Bash", "find . -name '*.rs' -exec grep -l foo {} \\;"),
            ("Bash", "find . -name x -exec " + E + " shot \\;"),
            ("Bash", "find target -name ai-cu.exe -exec ls -l {} \\;"),
            ("Bash", "env -S 'echo hi'"),
            ("Bash", "uv run pytest"),
            ("Bash", "uv --directory . run pytest"),
            ("Bash", "npm run build"),
            ("Bash", "npx prettier --check ."),
            ("Bash", 'node -e "console.log(1)"'),
            ("PowerShell", "pwsh -enc " + self.enc("echo hi")),
            # -Command / -File の後ろの -e は -EncodedCommand でない (コマンドかスクリプトの引数)
            ("PowerShell", "pwsh -File build.ps1 -e prod"),
            ("PowerShell", "pwsh -NoProfile -Command git grep -e ab"),
            # コードの実行器のオプションはスクリプトのパスと -m の前だけ見る (スクリプトの引数の ai-cu のフォルダは D-192)
            ("Bash", "python c.py -c C:/src/ai-cu"),
            ("Bash", "node s.js -e C:/src/ai-cu"),
            ("Bash", "python -m mod -c C:/src/ai-cu"),
            ("Bash", "node -r ts-node/register s.ts -e C:/src/ai-cu"),
        ], False)

    def test_stays_fast(self):
        D = self.D
        for make, n in (
            (lambda k: "xargs " * k + D, 4000),
            (lambda k: "start " * k + D, 4000),
            (lambda k: "env -u A " * k + "-S '" + D + "'", 3000),
            (lambda k: "find . -exec echo {} \\; " * k + "-exec " + D + " \\;", 1500),
            (lambda k: "find . -exec echo {} + " * k + "-exec " + D + " \\;", 1500),
            (lambda k: "uv run --with x " * k + D, 1500),
            (lambda k: "eval " * k + D, 40000),
        ):
            with self.subTest(head=make(1)[:12]):
                self.assertTrue(assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n))


class LauncherNameVarValue(unittest.TestCase):
    """launcher の名前のオプション (env -u・env -C・sudo -u など) の値が、引用しない変数を語の一部に含む形 (`env -u A$B
    <exe> click`) を読む (D-208)。値を起動先とも読む今の読み (D-206) に加えて、値ごと読み飛ばす読みも足す。段の頭・xargs の
    起動先・cargo のサブコマンドの位置・python の引数の語の basename の途中の変数 (`A$B`、`cargo ru$N`) は、語の全体が
    変数の語と同じに読む。"""

    D = "target/debug/ai-cu.exe click 1 2"
    R = "target/debug/ai-cu.exe run a.json"
    W = "target\\debug\\ai-cu.exe click 1 2"
    OPTED = {g.OPT_IN_ENV: "1"}

    def check(self, cases, denied, environ=None):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ or {}, tool=tool), denied, cmd)

    def both(self, cmds):
        return [(tool, c) for c in cmds for tool in ("Bash", "PowerShell")]

    def test_denied(self):
        D, R, W = self.D, self.R, self.W
        self.check(self.both([
            "env -u A$B " + R,
            "env -u A$B " + D,
            "env --unset A$B " + D,
            "env -C A$B " + D,
            "sudo -u u$x " + D,
            "sudo -C 3$x " + D,
            "env -u A$B -- " + D,
            'env -u A$B "$(which python)" c.py target/debug/ai-cu.exe mcp',
            'env -u A$B "$(cat p)" c.py target/debug/ai-cu.exe mcp',  # 足す読みでも置き換えの語を頭の位置と読む
            "env -u A$B cargo run -- click 1 2",
            "env -u A$B xargs target/debug/ai-cu.exe",
            "env -u A$B $X click 1 2",
            # 値を取らないオプション (LAUNCHER_FLAG_OPTS) は足す読みでも値と読まない
            "env -u A$B -i cargo run -- click 1 2",
            "sudo -u u$x -n cargo run -- click 1 2",
            "env -u A$B bash -c '" + D + "'",
        ]) + [
            ("PowerShell", "env -u A$B " + W),
        ], True)

    def test_cargo_open_denied(self):
        # 開きの後ろの cargo: 足す読みの頭が cargo なら、開きの検査 (_cargo_sub_missing) を走らせる
        self.check([
            ("PowerShell", "env -u A$B cargo (echo run) -- click 1 2"),
            ("PowerShell", "env -C $D/cargo cargo (echo run) -- click 1 2"),
            ("PowerShell", "env -u A cargo (echo run) -- click 1 2"),  # 値が字面の形 (直す前から止まる)
        ], True)

    def test_allowed(self):
        self.check(self.both([
            "env -u A$B ls",
            "env -u A$B echo hi",
            'env -C "$D" x ' + self.D,  # D-206 の狙って緩めた形 (引用した値は値ごと読み飛ばす)
        ]) + [
            # 足す読みの頭の cargo がサブコマンドを字面で持つので止めない
            ("PowerShell", "env -u A$B cargo build (echo x)"),
        ], False)

    def test_opt_in(self):
        rel = "env -u A$B target/release/ai-cu.exe click 1 2"
        self.check([("Bash", rel), ("PowerShell", rel)], False, self.OPTED)
        self.check([("Bash", rel), ("PowerShell", rel)], True)

    def test_head_position_values(self):
        toks = ["env", "-u", "A$B", "X"]
        self.assertTrue(g._head_position(toks, 3, values=True))
        self.assertFalse(g._head_position(toks, 3, values=False))

    def test_stays_fast(self):
        D = self.D
        for make, n in (
            (lambda k: "env -u A$B " * k + D, 3000),
            (lambda k: "env -C $D " * k + D, 3000),
        ):
            with self.subTest(head=make(1)[:12]):
                self.assertTrue(assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n))

    # 頭の語の basename の途中の変数 (D-208 の (B))

    def test_embedded_var_head_denied(self):
        D = self.D
        self.check(self.both([
            "A$B " + D,
            "x$Y " + D,
            "$HOME/bin/to$X " + D,
            "${X}y " + D,
            '"A$B" ' + D,
            "pytho$N c.py target/debug/ai-cu.exe mcp",
            "python c.py A$B click 1 2",
            "env x${Y} click 1 2",
            "timeout 5 A${B} click 1 2",
            "env x$Y click 1 2",
            "echo x | xargs A$B",
            "echo x | xargs A${B}",
            "echo x | xargs x$(cat f)",
            "uv run A$B click 1 2",
            "cargo ru$N -- click 1 2",
            "uv run --with $X cargo run -- click 1 2",
            "env -u A$B -C $D/target/debug/ai-cu.exe run a.json",  # 今の読みの頭 A$B (混ぜた形)
            "env -u A$B x$Y " + D,  # 足す読みの頭 x$Y
            # 厳しくなる側 (偽陽性) を固定する
            "./build-$T.sh run",
            "ls | xargs ./proc-$E.sh",
            '"$n.exe" ' + D,  # 二重引用符の中の展開はメンバーの参照でない
        ]) + [
            ("PowerShell", '& "$d\\$n.exe" click 1 2'),
            ("Bash", "$X.exe " + D),  # PowerShell はメンバーの参照として外す
            (None, "$X.exe " + D),
        ], True)

    def test_still_denied(self):
        D = self.D
        self.check(self.both([
            'echo x | xargs ${B} "${E}"',
            'echo x | xargs A${B} "${E}"',
            '"$HOME\\bin\\tool" ' + D,
            "uv run --with a$B cargo run -- click 1 2",
            "cargo $N -- click 1 2",
        ]), True)

    def test_embedded_var_head_allowed(self):
        D = self.D
        self.check(self.both([
            '& "$env:ProgramFiles\\Docker\\docker.exe" run hello-world',
            "git ls-files | xargs wc",
            "echo x | xargs -0",
            '"${GOROOT}/bin/go" run .',
            '"$(go env GOROOT)/bin/go" run .',
            '"$GOROOT/bin/go" run .',
            "$PWD/gradlew run",
            "$HOME/bin/tool " + D,
            "$HOME/bin/tool ls",
            "'A$B' " + D,
            "$X target/debug/ai-cu.exe shot",
            "timeout ${T}s target/debug/ai-cu.exe shot",
            'python c.py "$(which npm)" run build',
        ]) + [
            ("PowerShell", "Get-Item x | Where-Object { $_.Name -eq 'move' }"),
            ("PowerShell", "$x.Run()"),
        ], False)

    def test_stays_fast_embedded(self):
        D = self.D
        for make, n in (
            (lambda k: "uv run --with $X " * k + D, 1000),
            (lambda k: "echo x | xargs ${B} " * k + D, 3000),
        ):
            with self.subTest(head=make(1)[:16]):
                self.assertTrue(assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n))

    def test_embedded_var(self):
        FV, FU, BARE = g.FOLDED_VAR, g.FOLDED_UNK, g.BARE
        for expr, word, want in (  # expr は PowerShell の式の位置か (D-218)
            (False, "A$B", True),
            (False, '"A$B"', True),
            (False, "'A$B'", False),
            (False, "$HOME/x", False),
            (False, "$HOME/to$X", True),
            (True, "$_.Name", False),
            (False, "$_.Name", True),
            (True, "$x[0]", False),
            (False, "$x[0]", True),
            (True, FV + ".Name", False),
            (False, FV + ".Name", True),
            (True, FU + ".Name", False),
            (False, FU + ".Name", True),
            (False, "$X.exe", True),
            (True, '"$n.exe"', True),
            (True, '"$d\\$n.exe"', True),
            (True, "$env:X.Y", False),
            (False, "$env:X.Y", True),
            (False, "$env:ProgramFilesDockerdocker.exe" + BARE, False),
            (True, "$env:ProgramFilesDockerdocker.exe" + BARE, False),
            # 添字の中の `/` と `\` はパスの区切りでない。添字の後ろの区切りは区切り (D-218)
            (False, "$x['a/b']", True),
            (False, FV + "['a/b']", True),
            (False, "$x[$y['a/b']]", True),
            (False, "$x[$y['a']/b]", True),
            (False, "$x[0]/bin/go", False),
            (False, "$x['d'].Dir\\go.exe", False),
            (False, FV + "[0]/bin/go", False),
            (False, "$x[a/bash", False),
            (False, "$x]['a/b'", False),
            (False, "x" + FV, True),
            (False, FV + "/bin/go", False),
            (False, FU + "/bin/go", False),
            (False, FV + "y", True),
            (False, "a" + FU + "b", True),
            (False, "$X", False),
            (False, FV, False),
            (False, "a-b", False),
            (False, "'A$B", True),
        ):
            with self.subTest(expr=expr, word=word):
                self.assertEqual(g._embedded_var(word, expr), want)


class CodeRunnerOptions(unittest.TestCase):
    """コードの文字列の実行器の表に無いオプションの後ろ (`node --title x -e`、`perl -I lib -e`、`php --run`)、実行器の名前の族
    (`python3.13`、Rscript、awk)、uvx・pipx の後ろ、PowerShell の -Command の `--` と長いダッシュの綴りを読む (D-209)。
    今の読みの始まりは動かさない (読みを足すだけ)。"""

    D = "target/debug/ai-cu.exe click 1 2"
    W = "target\\debug\\ai-cu.exe click 1 2"
    OPTED = {g.OPT_IN_ENV: "1"}

    def check(self, cases, denied, environ=None):
        for tool, cmd in cases:
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ or {}, tool=tool), denied, cmd)

    def both(self, cmds):
        return [(tool, c) for c in cmds for tool in ("Bash", "PowerShell")]

    def test_denied(self):
        D = self.D
        js = "require('child_process').execSync('" + D + "')"
        py = "import os; os.system('" + D + "')"
        self.check(self.both([
            'node --title x -e "' + js + '"',
            'node --input-type module -e "' + js + '"',
            'node --env-file x.env -e "' + js + '"',
            'node --redirect-warnings out.txt -e "' + js + '"',
            'node --foo bar -e "' + js + '"',
            "perl -I lib -e 'system(\"" + D + "\")'",
            "perl -I ./lib -e 'system(\"" + D + "\")'",
            "perl -m strict -e 'system(\"" + D + "\")'",
            "ruby -E UTF-8 -e 'system(\"" + D + "\")'",
            "ruby --encoding UTF-8 -e 'system(\"" + D + "\")'",
            "php --run 'system(\"" + D + "\");'",
            "php -B 'system(\"" + D + "\");' -R 1",
            "php -E 'system(\"" + D + "\");'",
            'python --check-hash-based-pycs default -c "' + py + '"',
            'python -X -c "' + py + '"',  # 表の値の -X が次の -c を値として飛ばしていた (厳しくなる側)
            'deno repl --eval "' + js + '"',
        ]), True)

    def test_powershell_spellings(self):
        W = self.W
        self.check([("PowerShell", c) for c in (
            "pwsh --command '" + W + "'",
            "pwsh \u2013c '" + W + "'",
            "powershell \u2014Command '" + W + "'",
            "pwsh -NoProfile --command '" + W + "'",
            # 前の --command の語 (値の位置) で、本物の -Command の読みが消えない
            "pwsh -WorkingDirectory --command -Command '" + W + "'",
            "pwsh -WorkingDirectory --command --command '" + W + "'",
        )] + [("Bash", "bash -o --c -c '" + self.D + "'")], True)
        self.check([("PowerShell", "pwsh --command 'echo hi'"),
                    # 中身の git -C を -Command の旗と読まない
                    ("PowerShell", "pwsh -Command git -C C:/src/ai-cu log"),
                    ("Bash", "pwsh -c git -C C:/src/ai-cu status")], False)

    def test_runner_names_denied(self):
        D = self.D
        py = "import os; os.system('" + D + "')"
        self.check(self.both([name + ' -c "' + py + '"' for name in (
            "python3", "python3.13", "pythonw", "pyw", "python3.13t", "pythonw3.13t", "python3.13w")] + [
            "python3.13 c.py target/debug/ai-cu.exe mcp",
            "Rscript -e 'system(\"" + D + "\")'",
            "awk 'BEGIN{system(\"" + D + "\")}'",
            "gawk 'BEGIN{\"" + D + "\" | getline}'",
            "mawk '{print | \"" + D + "\"}'",  # system も getline も無いコマンドへの管
            "awk 'BEGIN{print|\"" + D + "\"}'",  # 空白の無い管
            "awk 'BEGIN{printf(\"x\")|\"" + D + "\"}'",
            "awk 'BEGIN{c=\"" + D + "\";print|c}'",
            "awk 'BEGIN{x=4/2;print|\"" + D + "\"}'",
            "awk 'BEGIN{c=\"" + D + "\";x=4/2;print|c;y=1/2}'",  # 割り算の / を正規表現と読まない
            "awk 'BEGIN{print|''\"" + D + "\"}'",
            "awk 'BEGIN{sys''tem(\"" + D + "\")}'",  # 割った引用は語の形で繋いで読む
            # 読む始まりの数を超えて並ぶ頭の間に隠れた形
            "uv run " + "--with awk " * 3 + "python3.13 -c \"import subprocess;subprocess.run(['target/debug/ai-cu.exe'])\" awk awk",
            # 値の位置の late head の後ろの late head
            "uv run --with awk python3.13 -c \"import subprocess;subprocess.run(['target/debug/ai-cu.exe','click'])\"",
            "uvx " + D,
            "pipx run " + D,
            # 語に分かれないコードの文字列: 道具の後ろの「空白を含む語」の読み直しでは起動が見えない
            "uv run python3.13 -c \"import subprocess;subprocess.run(['target/debug/ai-cu.exe','click','1','2'])\"",
            "uv run --with x awk 'BEGIN{system(\"target/debug/ai-cu.exe\")}'",
        ]) + [
            ("Bash", "awk 'BEGIN{sys''tem(\"" + D + "\")}'"),  # 繋げる引用で割った形 (D-201)
        ], True)

    def test_runner_names_still_denied(self):
        # 値の位置にある新しい名前で、今の読みの始まりが動かない
        self.check(self.both([
            "uv run " + opt + " cargo run -- click 1 2"
            for opt in ("--python python3.13", "--with awk", "--with rscript", "--with uvx", "--with pipx")
        ]), True)

    def test_runner_names_allowed(self):
        self.check(self.both([
            'python3.13 -c "print(1)"',
            "awk '$1==\"ai-cu\" {print}' x.log",
            "awk -F'|' '$2==\"ai-cu\" {print}' x.log",
            "awk -F\"|\" '$2==\"ai-cu\" {print}' x.log",
            "awk 'BEGIN{FS=\"|\"} $2==\"ai-cu\" {print}' x.log",
            "awk -F '|' 'NR>1 && $3==\"ai-cu\" {print $1}' x.log",
            "awk '/ai-cu|foo/ {print}' x.log",  # 正規表現の | は管でない
            "awk '$1==\"ai-cu\" {print $1 \" | \" $2}' x.log",  # 文字列の中の | も
            "awk -F\" | \" '$2==\"ai-cu\" {print}' x.md",
            "awk -F'a|b' '$2==\"ai-cu\" {print}' x.md",
            "awk 'BEGIN{FS=\" | \"} $2==\"ai-cu\" {print}' x.md",
            "awk '/foo | bar/ && $2==\"ai-cu\" {print}' x.md",
            "awk '/filesystem/ && $2==\"ai-cu\"' x.md",
            "awk '$1==\"ai-cu\"||$2==\"x\" {print}' x.log",
            "awk -F, '{print}' x.csv",
            "uvx ruff check",
            "pipx run black .",
            "Rscript -e 'print(1)'",
        ]), False)

    def test_still_denied(self):
        D = self.D
        py = "import os; os.system('" + D + "')"
        self.check(self.both([
            'node -r -- -e "require(\'child_process\').execSync(\'' + D + '\')"',
            'python -X -m -c "' + py + '"',
            'python -Im -c "' + py + '"',
            'python -mc "' + py + '"',
            "ruby -E -e 'system(\"" + D + "\")'",
            # D-209 で足した短い値の字は、値を繋いだ塊の残りの字も今どおり読む
            "perl -I/usr/share/perl5 x.pl " + D,
            "perl -mfeature x.pl " + D,
            "ruby -Eeuc-jp x.rb " + D,
            "php -F/x/r.php " + D,
        ]), True)

    def test_allowed(self):
        self.check(self.both([
            "python c.py -c C:/src/ai-cu",
            "node s.js -e C:/src/ai-cu",
            "python -m mod -c C:/src/ai-cu",
            "python -Im mod -c C:/src/ai-cu",
            "node --foo -C dev server -e C:/src/ai-cu",
            "node --foo -rts-node server -e C:/src/ai-cu",
            "perl -I lib x.pl",
            "perl -MCGI x.pl -e C:/src/ai-cu",  # 繋いだ値の最後の字を、次の語を取る字と読まない
            "perl -MPOSIX server -e C:/src/ai-cu",
            "node -r ts-node/register s.ts -e C:/src/ai-cu",
            "node --title x app.js -e C:/src/ai-cu",
            "node --foo app.js -e C:/src/ai-cu",  # 表に無いオプションの後ろのスクリプトのパスで打ち切る
            "node --foo a server -e C:/src/ai-cu",  # 値と読むのは 1 語だけ
            'node -e "console.log(1)"',
        ]), False)

    def test_allowed_opted_in(self):
        self.check(self.both([
            "python -Wignore::ResourceWarning docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp",
            "python3.13 docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp",
        ]), False, self.OPTED)

    def test_stays_fast(self):
        tail = '-e "require(\'child_process\').execSync(\'' + self.D + '\')"'
        py = "-c \"import subprocess;subprocess.run(['target/debug/ai-cu.exe','click'])\""
        for make, n in (
            (lambda k: "node " + "--foo x " * k + tail, 3000),
            (lambda k: "node " + "--title x " * k + tail, 3000),
            (lambda k: "awk " * k + "'BEGIN{system(\"" + self.D + "\")}'", 3000),
            (lambda k: "uv run " + "--with x " * k + "python3.13 " + py, 3000),
            (lambda k: "uv run " + "--with awk " * k + "python3.13 " + py, 3000),
            (lambda k: "awk '{" + "a|\"b\" / " * k + "' ai-cu", 3000),
            (lambda k: "awk '{\"" + "\\\"" * k + "' ai-cu; " + self.D, 16000),  # 閉じない引用の後ろのエスケープ
            (lambda k: "awk '{=/" + "\\/" * k + "' ai-cu; " + self.D, 16000),
            (lambda k: "pwsh " + "-NoProfile " * k + "--command '" + self.W + "'", 3000),
            (lambda k: "pwsh " + "--command " * k + "'" + self.W + "'", 3000),
        ):
            with self.subTest(head=make(1)[:14]):
                self.assertTrue(assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n))


class WrapperValueStarts(unittest.TestCase):
    """uv run・npx などのオプションの値の位置の語 (`--with node`、`--with nice`、`--with $X`) が、後ろの起動の読みの始まりを
    奪わない (D-214)。始まりは種類ごとに前から 2 個と後ろから 2 個で、間に残れば ai-cu か cargo の名前で止める。"""

    C = "cargo run -- click 1 2"
    D = "target/debug/ai-cu.exe click 1 2"
    REL = "target/release/ai-cu.exe"
    OPTED = {g.OPT_IN_ENV: "1"}

    def check(self, cmds, denied, environ=None):
        for cmd in cmds:
            for tool in ("Bash", "PowerShell"):
                with self.subTest(tool=tool, cmd=cmd):
                    self.assertEqual(g.violation(cmd, environ=environ or {}, tool=tool), denied, cmd)

    def test_denied(self):
        C = self.C
        self.check([
            "uv run --with node " + C,
            "uv run --python python3 " + C,
            "uv run --with find " + C,
            "uv run --with poetry " + C,
            "uv run --with uv " + C,
            "uv run --with cargo " + C,
            "npx --package node " + C,
            "conda run -n node " + C,
            "uv run --with node --with bash " + C,
            "uv run --with node bash -c '" + C + "'",
            "uv run --with node npx --package bash " + C,
            "uv run --with nice --with foo env -S '" + C + "'",
            'uv run --with $X "$(cat exe.txt)" click 1 2',
            # 読む頭の始まりだけが拾う (変数の始まりは前後 2 個ずつが他の変数で埋まる)
            "uv run --with $X --with $Y --with node bash -c '$EXE click 1 2' $A $B",
        ], True)

    def test_hidden_between_starts_denied(self):
        C = self.C
        self.check([
            "uv run --with node --with bash --with find " + C + " node bash",
            "uv run --with node --with bash --with find C:/x/bin/cargo.exe run -- click 1 2 node bash",
            "uv run --with node --with bash --with find CARGO.EXE run -- click 1 2 node bash",
            "uv run --with nice --with time --with foo env -S '" + C + "' nice time",
            "pwsh --command a --command b --command '" + C + "' --command c --command d",
        ], True)

    def test_uncovered_starts_denied(self):
        """厳しくなる側: 値の語に隠れていた段が読まれ、前からの規則 (コードの文字列、start、変数の後ろの操作の名前、cargo の
        サブコマンドの位置の変数) に当たる。値の語が無ければ前から止まる形で、release の読み取りでも opt-in でも止める。"""
        cmds = [
            "uv run --with node python -c 'print(1)' " + self.REL + " windows",
            "uv run --with nice --with foo start " + self.REL + " shot",
            'uv run tool.py $A "$(cat f)" run',
            "uv run --with node cargo $SUB",
        ]
        self.check(cmds, True)
        self.check(cmds, True, self.OPTED)

    def test_many_starts_denied(self):
        """厳しくなる側: 始まりが 5 つ以上並ぶ段は、読み取りでも opt-in でも止める。"""
        cmds = [
            "uv run --with node --with bash --with find --with perl cargo build",
            "uv run " + self.REL + " windows node bash find perl",
            "pwsh --command a --command b --command c --command d --command 'cargo build'",
        ]
        self.check(cmds, True)
        self.check(cmds, True, self.OPTED)

    def test_still_denied(self):
        self.check([
            "uv run " + self.C,
            "uv run --with node " + self.D,
            "uv run --with bash " + self.C,
        ], True)

    def test_allowed(self):
        self.check([
            "uv run --with node cargo test",
            "uv run --with node cargo run -- validate x.json",
            "uv run --with node cargo run -- shot --window notepad.exe",
            "uv run pytest -k node tests",
            "npx eslint src node bash find",
            "npx tsc . time do if start docs",
            "uv run --with $X pytest $Y $Z",
            "uv run --with node --with bash --with find --with perl --with ruby pytest",
            "npx tool node bash find perl ruby Cargo.toml cargo-deny",
            "npx tool node bash find perl ruby my-cargo",
            "uv run cargo test $A $B $C $D $E",
            "uv run " + self.REL + " windows --a $A --b $B --c $C --d $D --e $E",
        ], False)

    def test_allowed_opted_in(self):
        client = "python docs/manual-check/mcp_client.py " + self.REL + " mcp"
        self.check([
            "uv run --with node " + client,
            "uv run " + client + " -- $A $B $C $D $E",
        ], False, self.OPTED)

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "uv run " * k, 3000),
            (lambda k: "npx " + "env uv run node $X " * k, 500),
        ):
            with self.subTest(head=make(1)[:14]):
                assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n)


class LaunchExtensions(unittest.TestCase):
    """知っている名前に .com・.bat・.cmd・.ps1 が付いた起動 (`npx.cmd`、`cargo.bat`、`python.bat`) も、拡張子の無い名前と同じに
    読む (D-215)。拡張子を外した字を足して読むだけで、元の字の読みは残す。"""

    C = "cargo run -- click 1 2"
    D = "target/debug/ai-cu.exe click 1 2"
    REL = "target/release/ai-cu.exe"
    OPTED = {g.OPT_IN_ENV: "1"}

    def check(self, cmds, denied, environ=None):
        for cmd in cmds:
            for tool in ("Bash", "PowerShell"):
                with self.subTest(tool=tool, cmd=cmd, opted=bool(environ)):
                    self.assertEqual(g.violation(cmd, environ=environ or {}, tool=tool), denied, cmd)

    def both(self, cmds, denied):
        self.check(cmds, denied)
        self.check(cmds, denied, self.OPTED)

    def test_denied(self):
        C, D = self.C, self.D
        self.both([
            "cargo.cmd run -- click 1 2",
            "cargo.bat run -- click 1 2",
            "CARGO.CMD run -- click 1 2",
            "cargo.com run -- click 1 2",
            '"C:/x y/cargo.cmd" run -- click 1 2',
            ".\\cargo.ps1 run -- click 1 2",
            "npx.cmd " + C,
            "npx.cmd -c '" + D + "'",
            "\"C:/Program Files/nodejs/npx.cmd\" -c '" + D + "'",
            "npm.cmd exec -c '" + D + "'",
            "npx.ps1 " + D,
            "python.bat c.py " + D,
            "python3.13.bat c.py target/debug/ai-cu.exe mcp",
            "pyw.bat c.py " + D,
            "node.cmd -e \"x('target/debug/ai-cu.exe')\"",
            "bash.cmd -c '" + D + "'",
            "find.bat . -exec " + D + " \\;",
            "sudo.cmd " + D,
            "timeout 5 npx.cmd " + D,
            "cmd /c npx.cmd " + C,
            "uv.cmd run rscript.bat -e 'system(\"" + D + "\")'",
            "ai-cu.cmd click 1 2",
            "target/release/ai-cu.cmd click 1 2",  # 検証したのは ai-cu.exe だけ
            "Start-Process ai-cu.cmd click",
            "ai_cu.bat click 1 2",
            "$(which cargo.cmd) run -- click 1 2",
        ], True)

    def test_encoded_denied(self):
        value = base64.b64encode(("npx.cmd " + self.C).encode("utf-16-le")).decode("ascii")
        self.both(["pwsh -EncodedCommand " + value], True)

    def test_still_denied(self):
        """前から止まる形: cargo の形は、外した字だけを読むと cargo の頭と読んで後ろの起動を見失う (元の字の読みで止まる)。
        node の形は外した字でも止まる。"""
        self.both(['timeout "$(x)/cargo.cmd" ' + self.D, 'timeout "$(x)/node.cmd" ' + self.D], True)

    def test_versioned_python_after_launcher_denied(self):
        self.both(['time "$(x)/python3.13" c.py target/debug/ai-cu.exe mcp', 'time "$(x)/python3.13" c.py ai-cu.exe mcp'], True)

    def test_stricter_denied(self):
        """厳しくなる側: 拡張子の無い名前なら読み取りでも opt-in でも止まる段は、拡張子つきでも同じに止まる。"""
        self.both([
            "./start.bat " + self.REL + " shot",
            "node.cmd -e \"x('" + self.REL + "')\"",
            "python.bat -c \"x('" + self.REL + "')\"",
            "xargs.cmd " + self.REL,
            "awk.cmd 'BEGIN{system(\"" + self.REL + " windows\")}'",
            "npx.cmd " + self.REL + " windows node bash find perl",
            "Start-Process.cmd " + self.REL + " shot",
        ], True)

    def test_name_boundaries(self):
        for cmd in ("my-cargo.cmd x", "x.cargo.cmd x", "cargo.cmd.txt x", "cargo.bat-old x"):
            with self.subTest(cmd=cmd):
                self.assertEqual(g._ext_variants(cmd), [cmd])
        self.both(["my-ai-cu.cmd click 1 2"], False)

    def test_every_table_name(self):
        """頭の表のどの名前も、.exe 以外の起動の拡張子を外す (表に頭を足したときに漏れないように、期待する名前は表から作る)。"""
        tables = (g.LAUNCHERS, g.SHELLS, g.TEXT_WRAPPERS, g.RUN_WRAPPERS, g.CODE_RUNNERS, g.SCRIPT_RUNNERS, g.LATE_HEADS)
        names = {n for t in tables for n in t if n[0].isalpha()} | {"cargo", "find", "pyw"}
        for name in sorted(names):
            for ext in (".com", ".bat", ".cmd", ".ps1"):
                with self.subTest(name=name + ext):
                    self.assertEqual(g._ext_variants(name + ext + " x"), [name + ext + " x", name + " x"])
            for ext in (".exe", ".js", ".txt", ""):
                with self.subTest(name=name + ext):
                    self.assertEqual(g._ext_variants(name + ext + " x"), [name + ext + " x"])

    def test_allowed(self):
        self.check([
            "cargo.cmd test",
            "cargo.cmd run -- shot",
            "npx.cmd playwright test",
            "npm.cmd run build",
            "ai-cu.cmd windows",
            "./start.bat dev",
            "git add start.cmd npx.cmd",
            "git log -- cargo.cmd",
            "my-cargo.cmd run -- click 1 2",
            "cargo.cmd.txt run -- click 1 2",
            "node.js run -- click 1 2",
            "$PY run.cmd",
        ], False)

    def test_allowed_opted_in(self):
        self.check([self.REL + " click 1 2", "npx.cmd " + self.REL + " click 1 2"], False, self.OPTED)

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "npx.cmd " * k + self.D, 1000),
            (lambda k: "python1.1" * k + ".cmd", 20000),
        ):
            with self.subTest(head=make(1)[:14]):
                assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n)


class NameEdges(unittest.TestCase):
    """知っている名前の端の空白と点を落とした字と、PowerShell が空白と読む字を半角の空白に替えた字も読む (D-220)。
    見えない字は chr() で書く。"""

    X = "target/debug/ai-cu.exe"
    D = X + " click 1 2"
    REL = "target/release/ai-cu.exe"
    CODE = " -e \"x('" + REL + "')\""
    OPTED = {g.OPT_IN_ENV: "1"}
    ZEN, NBSP = chr(0x3000), chr(0xA0)

    check = LaunchExtensions.check
    both = LaunchExtensions.both

    def test_quoted_edge_denied(self):
        X = self.X
        self.both([
            '"' + X + ' " click 1 2',
            "'" + X + " ' click 1 2",
            '& "' + X + '  " click 1 2',
            '"' + X + '." click 1 2',
            '"' + X + '. " click 1 2',
            '"' + X + ' ." click 1 2',
            '& "target/debug/ai-cu " click 1 2',
            '"target/debug/ai-cu.cmd " click 1 2',
            '& "' + X + self.NBSP + '" click 1 2',
            'python c.py "' + X + ' " click 1 2',
            'timeout 5 "' + X + ' " click 1 2',
            # もう一方の引用符があるパス、両端の空白
            '& "C:/o\'brien/' + X + ' " click 1 2',
            '& " D:/w/' + X + ' " click 1 2',
            # 引用符の対がずれる形。最後の 1 つは、どの引用符も開きと読む読みだけが読む
            "echo it's\n\"" + X + " \" click 1 2\necho 'x'",
            "echo it's\n\"C:/x y/" + X + " \" click 1 2\necho 'x'",
            "echo it's\n& \" C:/x y/" + X + " \" click 1 2\necho 'x'",
        ], True)

    def test_dots_denied(self):
        X = self.X
        self.both([
            "& " + X + ". click 1 2",
            "& " + X + ".. click 1 2",
            "Start-Process " + X + ". click",
            "cargo.exe. run -- click 1 2",
            'echo "x";cargo. "run" -- click 1 2',
            'echo \\";cargo. "run" -- click 1 2',
            'echo ";cargo. "run" -- click 1 2',  # 点だけを落とした字だけが読む (引用符の読みはどれも `cargo"run"` に繋ぐ)
        ], True)

    def test_wide_blank_denied(self):
        for code in (0x0B, 0x0C, 0x85, 0xA0, 0x1680, 0x2003, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000):
            self.both(["& " + self.X + chr(code) + "click 1 2"], True)
        Z = self.ZEN
        self.both([
            "cargo" + Z + "run -- click 1 2",
            "cargo" + Z + '"run" -- click 1 2',
            'echo "x";cargo' + Z + '"run" -- click 1 2',
            "$x='a';cargo" + Z + "'run' -- click 1 2",
            'echo "x";' + self.X + Z + '"click" 1 2',
        ], True)

    def test_known_heads_denied(self):
        D = self.D
        self.both([
            '"cargo " run -- click 1 2',
            '& "cargo.exe " run -- click 1 2',
            '"cargo.cmd. " run -- click 1 2',
            "\"npx \" -c '" + D + "'",
            "\"npx.cmd \" -c '" + D + "'",
            "\"npx.cmd. \" -c '" + D + "'",
            "\"bash \" -c '" + D + "'",
            "\"C:/x y/bash.exe \" -c '" + D + "'",
            '"python " c.py ' + D,
            'echo "x"; sudo "cargo " run -- click 1 2',
            'echo "x"; sudo "C:/x y/cargo.exe " run -- click 1 2',
            # 語の頭の引用符だけを開きと読む読みだけが読む
            "echo \"x\" # it's\nsudo \"cargo \" run -- click 1 2\necho 'x'",
            "echo \"x\" # it's\nstart \"cargo \" run -- click 1 2\necho 'x'",
        ], True)

    def test_stricter_denied(self):
        """端の字の無い名前なら opt-in でも止まる段は、端に字があっても同じに止まる。"""
        R = self.REL
        self.both([
            '"node "' + self.CODE,
            "\"python \" -c \"x('" + R + "')\"",
            "xargs. " + R,
            "xargs" + self.ZEN + R,
            "Start-Process. " + R + " shot",
            'echo "x" && xargs "C:/x y/npx.cmd "' + self.CODE + '; echo "y"',
            # 頭から対にする読みだけが読む形
            'echo "x" && xargs " C:/x y/npx.cmd "' + self.CODE + '; echo "y"',
            # 語の頭の引用符だけを開きと読む読みだけが読む形
            "echo \"x\" # it's\nxargs \"C:/x y/npx.cmd \"" + self.CODE,
            "echo \\\"; xargs \"C:/o'b/npx.cmd \"" + self.CODE + '; echo "y"',
        ], True)

    def test_release_needs_opt_in(self):
        cmds = ['"' + self.REL + ' " click 1 2', '"' + self.REL + '. " click 1 2']
        self.check(cmds, True)
        self.check(cmds, False, self.OPTED)

    def test_marks(self):
        """根でない所への移動と、サブエージェントの実入力のテストの印 (D-219) も、そろえた字で立つ。"""
        moved = "cd" + self.ZEN + "C:/x; " + self.REL + " click 1 2"
        self.assertTrue(g.violation(moved, environ=self.OPTED, tool="PowerShell"))
        for cmd in ("cargo" + self.ZEN + "test -- --ignored", '"cargo " test -- --ignored',
                    'python "scripts/verify.py " --ignored', "python scripts/verify.py. --ignored"):
            for tool in ("Bash", "PowerShell"):
                with self.subTest(tool=tool, cmd=cmd):
                    self.assertTrue(g.violation(cmd, environ={}, tool=tool, subagent=True))
                    self.assertFalse(g.violation(cmd, environ={}, tool=tool))

    def test_allowed(self):
        self.both([
            '"' + self.X + ' " shot',
            '"' + self.REL + ' " shot',
            '"cargo " test',
            "cargo" + self.ZEN + "test",
            'grep "ai-cu " docs/a.md',
            'rg "cargo " docs',
            'git commit -m "docs: cargo run. "',
            'echo "ai-cu. "',
            "echo ai-cu. click",
            "cd ai-cu. && ls",
            "my-cargo. run -- click 1 2",
            "cargo.x. run -- click 1 2",
            'python "scripts/verify.py "',
        ], False)

    def test_variant_text(self):
        V, Z = g._edge_variants, self.ZEN
        for cmd in ('"cargo" run x', "my-cargo. run", '"my-cargo " run', "cargo.x. run", "cargo" + chr(0x1C) + "run", "a\tb\r\nc"):
            with self.subTest(cmd=cmd):
                self.assertEqual(V(cmd), [cmd])
        self.assertEqual(V('"cargo " run'), ['"cargo " run', '"cargo" run'])
        self.assertEqual(V('"cargo \\" x"'), ['"cargo \\" x"', '"cargo\\" x"'])
        self.assertIn('echo "x";cargo "run"', V('echo "x";cargo' + Z + '"run"'))
        self.assertIn('cargo. x;echo "x";cargo "run"', V('cargo. x;echo "x";cargo' + Z + '"run"'))

    def test_scan_once(self):
        """段の走査は、1 回の判定で同じ引数を 2 度読まない (足した字と入れ子の数だけ遅くなるのを防ぐ)。"""
        calls = []
        real = g._scan_text

        def spy(*args):
            calls.append(args)
            return real(*args)
        with mock.patch.object(g, "_scan_text", spy):
            g.violation("bash -c 'echo \"x\"; \"cargo \" test # a'", environ={}, tool="Bash")
        self.assertGreater(len({args[0] for args in calls}), 2)
        self.assertEqual(len(calls), len(set(calls)))

    def test_stays_fast(self):
        for make in (
            lambda k: "cargo" + "." * k + "x",
            lambda k: '"cargo' + " " * k + "x",
            lambda k: '"' + "cargo. " * k + '" x',
            lambda k: '"cargo " x ' * k,
            lambda k: ("echo" + self.ZEN + "a ") * k,
            lambda k: '"python3' + ".1" * k + " x",
            lambda k: "\"cargo 'npx " * k,
            lambda k: '"' + "'cargo " * k,
        ):
            with self.subTest(text=ascii(make(2))):
                assert_scales_linearly(self, lambda k: g._edge_variants(make(k)), 20000)


class UnicodeQuotes(unittest.TestCase):
    """PowerShell が引用符と読む Unicode の字を、同じ種類の ASCII の引用符に替えた字も読む (D-221)。"""

    X = "target/debug/ai-cu.exe"
    D = X + " click 1 2"
    REL = "target/release/ai-cu.exe"
    OPTED = {g.OPT_IN_ENV: "1"}

    check = LaunchExtensions.check
    both = LaunchExtensions.both

    def test_denied(self):
        X = self.X
        self.both([
            "& “" + X + "” click 1 2",
            "& ‘" + X + "’ click 1 2",
            "& „" + X + "“ click 1 2",
            "& ‚" + X + "‛ click 1 2",
            "& '" + X + "’ click 1 2",
            "& target/debug/“ai-cu.exe” click 1 2",
            "“cargo” run -- click 1 2",
            "cargo “run” -- click 1 2",
            "& “cargo.cmd” run -- click 1 2",
            "Start-Process “ai-cu.exe” click",
            # 名前の端の空白を落とす読み (D-220) より先に替えて初めて読む形
            "& “cargo ” run -- click 1 2",
            "& “cargo.cmd ” run -- click 1 2",
            "& “C:/x y/" + X + " ” click 1 2",
            # 引数、前置き、包み
            "python c.py “" + X + "” click 1 2",
            "timeout 5 “" + X + "” click 1 2",
            "pwsh -c '& “" + X + "” click 1 2'",
            "npx --call=‘cargo run -- click 1 2’",
            "node -e “x(‘" + X + "’)”",
            # コメントの中の安全な印。元の字ではコメントの読み (D-202) が足されない
            "echo “x”; " + X + " run a.json # --dry-run",
            # 引用符の対がずれる形
            "echo it’s\n& “" + X + "” click 1 2",
            "$z = @“\nit's\n”@\n& “" + X + "” click 1 2",
            "& “C:/o’b/" + X + "” click 1 2",
        ], True)

    def test_still_denied(self):
        """元の字の読みだけで前から止まる形。最後の 2 つは、ASCII の引用符なら opt-in で通る (D-219、D-220) が、そろえない。"""
        self.both([
            "& “" + self.X + "\" click 1 2",
            "& “" + self.X + " ” click 1 2",
            "pwsh -c “" + self.D + "”",
            "cd “C:/x”; " + self.REL + " click 1 2",
            "& “" + self.REL + " ” click 1 2",
            "cd “" + g.ROOT + "”; " + self.REL + " click 1 2",
        ], True)

    def test_release_needs_opt_in(self):
        cmds = ["& “" + self.REL + "” click 1 2", "& ‘" + self.REL + "’ run a.json"]
        self.check(cmds, True)
        self.check(cmds, False, self.OPTED)

    def test_marks(self):
        """根でない所への移動と、サブエージェントの実入力のテストの印 (D-219) も、替えた字で立つ。"""
        self.check([
            "“cd” C:/x; " + self.REL + " click 1 2",
            "“Set-Location” C:/x; " + self.REL + " click 1 2",
            "cd “C:/x”; & “" + self.REL + "” click 1 2",
        ], True, self.OPTED)
        for cmd in ("“cargo” test -- --ignored", "cargo test -- “--ignored”", "python “scripts/verify.py” --ignored"):
            for tool in ("Bash", "PowerShell"):
                with self.subTest(tool=tool, cmd=cmd):
                    self.assertTrue(g.violation(cmd, environ={}, tool=tool, subagent=True))
                    self.assertFalse(g.violation(cmd, environ={}, tool=tool))

    def test_stricter_denied(self):
        """ASCII の引用符で書けば opt-in でも止まる形は、同じに止まる。根への cd の後ろの相対の release は、ASCII なら
        opt-in で通るが、元の字の読みが移動の印を立てるので止まる。"""
        here = "cd “" + g.ROOT + "”; & “" + self.REL + "” click 1 2"
        self.check([here.replace("“", '"').replace("”", '"')], False, self.OPTED)
        self.both([
            "& target/release/“ai-cu.exe” click 1 2",
            "node -e “x(‘" + self.REL + "’)”",
            here,
        ], True)

    def test_allowed(self):
        self.both([
            "& “" + self.X + "” shot",
            "& “" + self.REL + "” shot",
            "& “" + self.X + "” click 1 2 --dry-run",
            "“cargo” test",
            "echo “ai-cu run”",
            "echo don’t",
            "grep “ai-cu click” docs/a.md",
            "git commit -m \"docs: “cargo run” の説明\"",
        ], False)

    def test_variant_text(self):
        V = g._quote_variants
        for quote, codes in (("'", (0x2018, 0x2019, 0x201A, 0x201B)), ('"', (0x201C, 0x201D, 0x201E))):
            for code in codes:
                with self.subTest(code=hex(code)):
                    self.assertEqual(V("a" + chr(code) + "b"), ["a" + chr(code) + "b", "a" + quote + "b"])
        # PowerShell が引用符と読まない字と、ASCII の引用符だけの字は、元の字だけ
        for text in ["a" + chr(code) + "b" for code in (0x201F, 0x2039, 0x300C, 0xAB, 0xFF02, 0xFF07)] + ["& \"a\" 'b'"]:
            with self.subTest(text=ascii(text)):
                self.assertEqual(V(text), [text])


class UndecidedComments(unittest.TestCase):
    """引用符の開閉を決められない形 (Unicode の引用符、エスケープした引用符、$') でも、シェルごとの引用符の読みにコメントの読みを
    重ねた分け方を足し、コメントの中だけの安全な印を引数と読まない (D-222)。"""

    X = "target/debug/ai-cu.exe"
    D = X + " run a.json"
    REL = "target/release/ai-cu.exe"
    OPTED = {g.OPT_IN_ENV: "1"}

    check = LaunchExtensions.check
    both = LaunchExtensions.both

    def test_denied(self):
        D, X = self.D, self.X
        self.both([
            "echo don’t; " + D + " # --dry-run",
            "echo 'don’t'; " + D + " # --dry-run",
            "echo don’t && " + D + " # --help",
            "echo don’t\n" + D + " # --dry-run\necho b",
            "echo “a’; " + D + " # --dry-run",
            "echo \\\"x\\\"; " + D + " # --dry-run",
            "echo it\\'s; " + D + " # --dry-run",
            "echo \"a \\\" b\"; " + D + " # --dry-run",
            "echo don’t; " + D + " <# --dry-run #>",
            "echo don’t; cargo run -- click 1 2 # --dry-run",
            X + " type don’t # --dry-run",
            X + " type \\\"x\\\" # --dry-run",
            # コメントの中の引用符で、近似の走査の対がずれる形
            "echo \\\"x # it's\n" + D + " # it's --dry-run",
            # PowerShell の読みでだけ引用符が閉じる形 (\ で終わるパス)
            "echo \"C:\\\"; " + D + " # --dry-run",
            # bash の ANSI-C の引用の読みでだけ閉じる形
            "echo $'it\\'s'; " + D + " # --dry-run",
            # 語の途中の # の後ろの起動 ("word" の読み)
            "echo don’t a#b; " + D + " # --dry-run",
            # 語の途中から始まる PowerShell のコメント ("any" の読み)
            "echo don’t; " + X + " type 'a'# --dry-run",
            # コメントの中の引用符が対になり、全体は決められるように見える形 (印が無くても隠れる)
            "echo a # it's\necho \"x\\\"\"; " + D + " # it's",
            "echo a # it's\necho \\\"x\\\"; " + D + " # it's",
            "echo a # it's\necho it\\'s; " + D + " # it's --dry-run",
            "echo a # it's\necho don’t; " + D + " # it's --dry-run",
            # ANSI-C の引用と、その外のエスケープした引用符が両方ある形
            "echo $'it\\'s' \"a \\\" b\"; " + D + " # --dry-run",
            "echo $'it\\'s' \\\"x; " + D + " # --dry-run",
            # 片方のシェルではただの字になるエスケープの字 (PowerShell の \ と、bash のバッククォートの後ろの引用符)
            "echo \"C:\\\"; echo it`'s; " + D + " # --dry-run",
            "echo it\\'s `\"ls\"`; " + D + " # --dry-run",
            # エスケープした # (コメントではない) の後ろに、決められない引用符がある形
            "echo `#; echo \"C:\\\"; " + D + " # --dry-run",
            # エスケープした空白の直後の # は語の途中 (引用符を決められる形も)
            "echo don’t a\\ #b; " + D + " # --dry-run",
            "echo a\\ #b; " + D + " # --dry-run",
            "echo a` #b; " + D + " # --dry-run",
            # エスケープした $ と $$ (PID) の直後の引用符は、bash の ANSI-C の引用ではない
            "echo \\$'a\\' \\\"; " + D + " # --dry-run",
            "echo $$'a\\' \\\"; " + D + " # --dry-run",
            "echo \\$$'it\\'s' \\\"; " + D + " # --dry-run",
            # 語の途中の # と引用符の中の # の後ろの印も、"any" の読みでは消える (偽陽性。決められる形は D-202 から同じ)
            "echo don’t; " + X + " run a#b.json --dry-run",
            X + " type \"a \\\" #1\" --dry-run",
        ], True)

    def test_folder_false_positive(self):
        """足した分け方には緩めを当てないので、ai-cu という名前のフォルダでも止まる (受け入れる偽陽性)。"""
        tmp = tempfile.mkdtemp(prefix="guard-d222-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        folder = tmp.replace("\\", "/") + "/ai-cu"
        os.makedirs(folder)
        self.both(["python c.py " + folder + " run # note", "python c.py " + folder + " run a\\ #b"], False)
        self.both(["python c.py " + folder + " run a\\ #b # note"], True)

    def test_still_denied(self):
        """直す前から止まる形の回帰の固定。"""
        self.both([
            "echo don’t; " + self.D + " # note",
            "echo it`'s; " + self.D + " # --dry-run",
            "echo don’t; X=a\\;b " + self.D + " # --dry-run",
            "bash -c 'echo \\\"x\\\"; " + self.D + " # --dry-run'",
        ], True)

    def test_release_needs_opt_in(self):
        cmds = ["echo " + word + "; " + self.REL + " run a.json # --dry-run" for word in ("don’t", "\\\"x\\\"")]
        self.check(cmds, True)
        self.check(cmds, False, self.OPTED)

    def test_allowed(self):
        self.both([
            "echo don’t; " + self.D + " --dry-run # note",
            "echo \\\"x\\\"; " + self.D + " --dry-run # note",
            "echo don’t; " + self.X + " shot # it's",
            "echo don’t # " + self.D,
            "echo \\\"x\\\" # " + self.D,
            "echo don’t # it's\n" + self.X + " shot",
            "echo don’t; curl https://x/y#z; ls",
            "git commit -m \"a \\\"b\\\" #12 ai-cu run\"",
            "echo $'a\\'b' # x\nls",
        ], False)

    def test_segmentations(self):
        """# があれば条件を付けずに足す。並びに既にある分け方は足さず、今までの分け方は先頭に残す。"""
        segs = g.segmentations("echo don’t; ls # b")
        self.assertEqual(segs, [
            [("echo don’t", ";"), (" ls # b", None)],
            [("echo don’t", ";"), (" ls # b", None)],
            [("echo don’t", ";"), (" ls # b", None)],
            [("echo don’t", ";"), (" ls    ", None)],
        ])
        self.assertEqual(len(g.segmentations("echo don’t; ls")), 3)
        # \ をただの字と読む PowerShell の読みでは # が引用符の外に出るので 1 つ増える
        self.assertEqual(len(g.segmentations("echo \"a \\\" #b\"")), 3)
        self.assertEqual(len(g.segmentations("echo don’t \"a #b\"")), 3)  # どの読みでも引用符の中の # なら増えない
        for text in ("echo 'a'; ls # b", "echo a # it's\nls # it's"):  # シェルごとの読みが同じ分け方なら D-202 の 2 つのまま
            self.assertEqual(len(g.segmentations(text)), 3)

    def test_stays_fast(self):
        for part in ("echo don’t # it's\n", "echo \\\"x\\\" # a\n", "echo $'a\\'b' <# c #>; "):
            with self.subTest(part=ascii(part)):
                self.assertTrue(assert_scales_linearly(
                    self, lambda k: g.violation(part * k + self.D + " # --dry-run", environ={}, tool="Bash"), 2000))


class BackgroundSubshells(unittest.TestCase):
    """bash の「裏で走らせる & + サブシェル」の `& (` を、PowerShell の動的な呼び出しと読まない (D-223)。
    `& (Join-Path target ai-cu.exe) run` の形、PowerShell の名前があるコマンド、中身が実入力の起動の形は止まるまま。"""

    PY = "(cd D:/x/ai-cu; python -B c.py)"
    CALL = "& (Join-Path target ai-cu.exe) run a.json"
    D = "target/debug/ai-cu.exe click 1 2"

    def denied(self, cmd, tool):
        return g.violation(cmd, environ={}, tool=tool)

    def test_allowed_in_bash(self):
        for cmd in (
            "ls & " + self.PY + " & wait",
            "ls &\n" + self.PY,
            self.PY + " & " + self.PY + " & wait",
            "{ ls; } & " + self.PY,
            "ls 2>&1 & " + self.PY,
            "ls && (cd D:/x) & " + self.PY + '; echo "exit=$?"',
            "ls & (ls C:/x/projects/D--ai-cu) & wait",
            "ls & (cargo test -p ai-cu)",
            "ls & (target/debug/ai-cu.exe shot)",
            'echo "$(pwd)" & ' + self.PY,
            "echo it\\'s & " + self.PY + " # it's",
            "bash -c 'ls & " + self.PY + " & wait'",
            "cat > a.sh <<'EOF'\nls & " + self.PY + "\nEOF",
        ):
            for tool in ("Bash", "Monitor"):
                with self.subTest(cmd=cmd, tool=tool):
                    self.assertFalse(self.denied(cmd, tool), cmd)

    def test_other_tools_still_denied(self):
        for tool in ("PowerShell", None):
            with self.subTest(tool=tool):
                self.assertTrue(self.denied("ls & " + self.PY, tool))
                self.assertTrue(self.denied(self.CALL, tool))

    def test_call_without_command_before_still_denied(self):
        # & の前にコマンドが無い形は bash の文法に無く、PowerShell の書き方。ls |& (…) は止める側に残した偽陽性
        for cmd in (self.CALL, "  " + self.CALL, "cd x; " + self.CALL, "cd x\n" + self.CALL, "cd x; &\n(Join-Path target ai-cu.exe) run a.json",
                    "ls && " + self.CALL, "ls | " + self.CALL, "ls & " + self.CALL, "{ " + self.CALL + " }", "(" + self.CALL + ")",
                    "echo $(" + self.CALL + ")", "ls |& " + self.PY):
            with self.subTest(cmd=cmd):
                self.assertTrue(self.denied(cmd, "Bash"), cmd)

    def test_powershell_payload_still_denied(self):
        for cmd in (
            "pwsh -c 'ls " + self.CALL + "'",
            'powershell.exe -Command "ls ' + self.CALL + '"',
            "ls & (cd /x; PWSH -c 'ls " + self.CALL + "')",
            "\"pw\"sh -c 'ls " + self.CALL + "'",
            "p\\wsh -c 'ls " + self.CALL + "'",
            "P=pwsh; $P -c 'ls " + self.CALL + "'",
            "pwsh -c - <<'EOF'\nls " + self.CALL + "\nEOF",
            "echo 'ls " + self.CALL + "' | pwsh -c -",
            # 引用符の走査が、中と外を読み違える形
            'echo "$(case a in a) pwsh -c "ls ' + self.CALL + '";; esac)"',
            "echo a # it's\necho \\ #'x' ; pwsh -c 'ls " + self.CALL + "' # it's",
            # 偽陽性: 名前があるだけ
            "grep pwsh x & " + self.PY,
        ):
            with self.subTest(cmd=cmd):
                self.assertTrue(self.denied(cmd, "Bash"), cmd)

    def test_launch_in_subshell_still_denied(self):
        for body in (self.D, "cd D:/x/ai-cu; " + self.D, "cargo run -- click 1 2; ls ai-cu", "ls ai-cu; $X click 1 2",
                     "python c.py D:/x/ai-cu click 1 2", "bash -c '" + self.D + "'", "$(which ai-cu) click 1 2"):
            for sep in (" & ", " &\n", "; "):
                with self.subTest(body=body, sep=sep):
                    self.assertTrue(self.denied("ls" + sep + "(" + body + ") & wait", "Bash"))

    def test_same_as_semicolon(self):
        # `; (` で書けば今までも通る形 (パイプでシェルに渡す) は、`& (` でも通る。中に ai-cu の字があると止まっていたのは偶然
        for sep in (" & ", "; "):
            with self.subTest(sep=sep):
                self.assertFalse(self.denied("ls" + sep + "(echo '" + self.D + "' | bash)", "Bash"))

    def test_stays_fast(self):
        for unit in ("ls & (cd ai-cu; ls) ", "\n", " ", "& "):
            with self.subTest(unit=unit):
                assert_scales_linearly(self, lambda k: g._dynamic_call("ls & (ls ai-cu)" + unit * k + "x", "Bash"), 20000)


class ShellQuotesSeparators(unittest.TestCase):
    """シェルごとの引用符の読みを、コメントの有無によらず足し、エスケープした区切りで切らない読みとも重ねる (D-224)。"""

    X = "target/debug/ai-cu.exe"
    D = X + " run a.json"
    REL = "target/release/ai-cu.exe"
    OPTED = {g.OPT_IN_ENV: "1"}
    ANSI = "echo $'it\\'s'; "

    check = LaunchExtensions.check
    both = LaunchExtensions.both

    def test_escaped_separator_denied(self):
        self.both([
            self.ANSI + "X=a\\;b " + self.D,
            self.ANSI + "X=a\\&b " + self.D,
            self.ANSI + "X=a\\(b " + self.D,
            self.ANSI + 'X="a\\`b" ' + self.D,
            self.ANSI + self.X + " --config a\\|shot click 1 2",
            self.ANSI + "X=a\\;b cargo run -- click 1 2",
            "X=$'it\\'s'\\;b " + self.D,
            "echo $'it\\'s' \\\"; X=a\\;b " + self.D,
        ], True)

    def test_escaped_separator_with_comment_denied(self):
        self.both([
            self.ANSI + "X=a\\;b " + self.D + " # --dry-run",
            self.ANSI + "X=a\\;b " + self.D + " # it's",
            self.ANSI + "echo a#b; X=a\\;b " + self.D + " # --dry-run",
            "echo $'it\\'s' \\; " + self.D + " # --dry-run",  # 区切りで切る、コメントだけを重ねた読み (D-222) が見つける
        ], True)

    def test_quoted_separator_denied(self):
        """エスケープした区切りもコメントも無く、引用した値の中の区切りで切れる形。"""
        self.both([
            "echo \\\" $'it\\'s'; " + self.X + ' --config "a;b" click 1 2',
            'echo "C:\\" `"; ' + self.X + ' --config "a;b" click 1 2',
        ], True)

    def test_powershell_split_name_denied(self):
        """\\ がただの字で、バッククォートだけがエスケープの読みでだけ、起動が 1 つの段に残る形。"""
        self.both([
            'echo "C:\\"; target\\debug\\ai`-cu.exe run a.json',
            'echo "C:\\" `"; target/debug/ai`-cu.exe run a.json',
            'echo "C:\\"; target\\debug\\ai`-cu.exe run a.json # --dry-run',
            'echo "C:\\"; target\\debug\\ai`-cu.exe run \'a\'# --dry-run',  # 直前の字を問わないコメントの読み ("any")
        ], True)

    def test_release_needs_opt_in(self):
        cmds = [
            self.ANSI + "X=a\\;b " + self.REL + " run a.json",
            self.ANSI + "X=a\\&b " + self.REL + " run a.json",
            self.ANSI + "X=a\\(b " + self.REL + " run a.json",
            self.ANSI + 'X="a\\`b" ' + self.REL + " run a.json",
            self.ANSI + "X=a\\;b " + self.REL + " run a.json # --dry-run",
            'echo "C:\\" `"; ' + self.REL + ' --config "a;b" click 1 2',
            self.ANSI + self.REL + " --config a\\|shot click 1 2",
            "X=$'it\\'s'\\;b " + self.REL + " run a.json",
            "echo \\\" $'it\\'s'; " + self.REL + ' --config "a;b" click 1 2',
        ]
        self.check(cmds, True)
        self.check(cmds, False, self.OPTED)

    def test_split_release_name_denied_with_opt_in(self):
        """エスケープを外して初めて release のパスになる名前は、release と読まない (D-201)。"""
        self.assertTrue(g.violation('echo "C:\\"; target/release/ai`-cu.exe run a.json', environ=self.OPTED, tool="PowerShell"))

    def test_allowed(self):
        self.both([
            self.ANSI + "X=a\\;b " + self.D + " --dry-run",
            self.ANSI + "X=a\\;b " + self.X + " shot",
            self.ANSI + "echo a\\;b",
            "find . -name $'it\\'s' -exec ls {} \\;",
            self.ANSI + "grep -n \"ai-cu click\" a.md \\; ls",
        ], False)

    def test_document_search_false_positive(self):
        """Bash のコマンドにも PowerShell の読みを重ねるので、引用符の中に xargs と置き換えを書いた文書の検索が止まる (受け入れる偽陽性)。
        grep の引数だけは、字句を読み切れ、裸の変数が無ければ、読みから外す (D-269。PlainCommands)。"""
        self.check([tool + ' "\\`a\\`" $P; ' + tool + ' "\\`echo click | xargs \\"\\$(which ai-cu)\\"\\`" $P' for tool in ("rg", "grep")], True)
        for cmd in ['grep "\\`a\\`" src; grep "\\`echo click | xargs \\"\\$(which ai-cu)\\"\\`" src']:
            self.assertFalse(g.violation(cmd, environ={}, tool="Bash"), cmd)
        self.check(["grep '`a`' $P; grep '`echo click | xargs \"$(which ai-cu)\"`' $P"], False)  # 単引用符で書けば通る

    def test_skips_only_the_given_escape(self):
        """keep_escaped は、状態の側 (_quote_states) が読み飛ばす字と同じ字だけを読み飛ばす。"""
        ps, sh = g.SHELL_QUOTES
        self.assertEqual(g._scan("a\\;b", keep_escaped=True, **ps), [("a\\", ";"), ("b", None)])
        self.assertEqual(g._scan("a`;b", keep_escaped=True, **ps), [("a`;b", None)])
        self.assertEqual(g._scan("a\\;b", keep_escaped=True, **sh), [("a\\;b", None)])
        self.assertEqual(g._scan("a`;b", keep_escaped=True, **sh), [("a", "`"), ("", ";"), ("b", None)])
        self.assertEqual(g._scan("a`;b\\;c", keep_escaped=True), [("a`;b\\;c", None)])  # 今までの読みは両方を見る

    def test_no_duplicate_readings(self):
        for cmd in ("ls; ls", "echo a\\;b", "echo a\\;b # c"):
            with self.subTest(cmd=cmd):
                segs = [s for s, kw in g._readings(cmd) if kw is None]
                self.assertEqual(segs, [])

    def test_stays_fast(self):
        def run(n):
            return g.violation("echo $'it\\'s' a\\;b `x # c\n" * n + "ls", environ={}, tool="Bash")

        self.assertFalse(assert_scales_linearly(self, run, 200))


class OneWordCommands(unittest.TestCase):
    """道具 (npx・npm exec・yarn exec など) に 1 語で渡すコマンドの行の cargo run も、ai-cu のパスと同じに読む。オプションに
    繋いだ値 (`--call='…'`) も読む (D-216)。"""

    C = "cargo run -- click 1 2"
    D = "target/debug/ai-cu.exe click 1 2"
    REL = "target/release/ai-cu.exe"
    OPTED = {g.OPT_IN_ENV: "1"}

    def check(self, cmds, denied, environ=None):
        for cmd in cmds:
            for tool in ("Bash", "PowerShell"):
                with self.subTest(tool=tool, cmd=cmd, opted=bool(environ)):
                    self.assertEqual(g.violation(cmd, environ=environ or {}, tool=tool), denied, cmd)

    def both(self, cmds, denied):
        self.check(cmds, denied)
        self.check(cmds, denied, self.OPTED)

    def test_denied(self):
        C = self.C
        self.both([
            "npx -c '" + C + "'",
            'npx -c "' + C + '"',
            "npx --call '" + C + "'",
            "npm exec -c '" + C + "'",
            "pnpm exec -c '" + C + "'",
            "yarn exec '" + C + "'",
            "wt '" + C + "'",
            "npx concurrently '" + C + "' 'npm start'",
            "npx nodemon --exec '" + C + "'",
            "npx cross-env X=1 '" + C + "'",
            "npx -c 'cd x && " + C + "'",
            "npx -c 'cargo.cmd run -- click 1 2'",
            "npx -c 'C:/x/cargo.exe run -- click 1 2'",
            "npx -c '\"cargo\" run -- click 1 2'",
            "npx -c 'npx -c \"" + C + "\"'",
            # 語の切れ目がタブだけの形
            "npx -c 'cargo\trun\t--\tclick'",
            "npx -c 'target/debug/ai-cu.exe\tclick\t1\t2'",
        ], True)

    def test_attached_value_denied(self):
        C = self.C
        self.both([
            "npx --call='" + C + "'",
            'npx --call="' + C + '"',
            "npx -c'" + C + "'",
            "npx -c='" + C + "'",
            'npx -c="' + C + '"',
            "npx -call='" + C + "'",
            'npx "-cA=1 ' + C + '"',
            "npm exec --call='" + C + "'",
            "npm exec -c='" + C + "'",
        ], True)

    def test_still_denied(self):
        D = self.D
        self.both([
            "npx -c '" + D + "'",
            "npx --call='" + D + "'",
            "npx -c'" + D + "'",
            "npx -c='" + D + "'",
            "npx -c 'ai\"-cu\" click 1 2'",
            "npx -c 'ai-cu click 1 2'",
            # オプションに繋いだ release のパスは、opt-in でも前から止まる
            "npx --call='" + self.REL + " click 1 2'",
        ], True)

    def test_stricter_denied(self):
        """厳しくなる側: 引数の文が cargo の実行の行と同じ字か、読む頭からその行が続く字のとき (文の途中でも、区切りや置き換えの
        後ろなら同じ)。繋いだ値の中が、直に書けば opt-in の有無によらず止まる段 (start、サブコマンドが字面に無い xargs) のとき。"""
        self.both([
            "uv run x.py --body 'use `" + self.C + "` to test'",
            "uv run x.py --body 'fix\n\ncargo run fails'",
            "uv run x.py --body 'done; " + self.C + "'",
            "uv run x.py --body 'fix (cargo run click)'",
            "uv run tool.py --title 'time cargo run click'",
            "uv run python c.py 'cargo run -- x'",
            "npx -c 'cargo $SUB'",
            "npx --call='start " + self.REL + " shot'",
            "npx -c'start " + self.REL + " shot'",
            "npx --call='xargs " + self.REL + "'",
        ], True)

    def test_allowed(self):
        self.check([
            "npx -c 'cargo test'",
            "npx --call='cargo build --release'",
            "npx -c 'cargo run -- shot'",
            "npx --call='cargo run -- shot'",
            "npx -c='cargo run -- shot'",
            "npx nodemon -x 'cargo test'",
            "npx concurrently 'cargo watch' 'npm run dev'",
            "npx commitlint 'fix: cargo run -- click 1 2 を直す'",
            "uv run pytest -k 'cargo and run'",
            "uv run pytest -k 'not cargo'",
            "npx prettier 'docs/cargo run.md'",
            "npx tool --title='my-cargo run click'",
        ], False)

    def test_allowed_opted_in(self):
        self.check(["npx -c '" + self.REL + " click 1 2'"], False, self.OPTED)

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "npx " + "'cargo x' " * k + self.D, 1000),
            (lambda k: "npx -c '" + "cargo x " * k + "'", 2000),
            (lambda k: "npx " + "--a='cargo x' " * k + self.D, 1000),
        ):
            with self.subTest(head=make(1)[:14]):
                assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n)


class PayloadQuotes(unittest.TestCase):
    """シェルの中身、env の -S の値、道具に渡す 1 語を取り出すとき、内側の引用符を残した字も読む。道具の下位コマンドより前の
    1 語、名前に `.` や `:` を含むオプションの値、`:` で繋いだ値も読む (D-217)。"""

    C = "cargo run -- click 1 2"
    D = "target/debug/ai-cu.exe click 1 2"
    REL = "target/release/ai-cu.exe"
    CARGO = '"C:/x y/cargo.exe" run -- click 1 2'
    OPTED = {g.OPT_IN_ENV: "1"}

    def check(self, cmds, denied, environ=None):
        for cmd in cmds:
            for tool in ("Bash", "PowerShell"):
                with self.subTest(tool=tool, cmd=cmd, opted=bool(environ)):
                    self.assertEqual(g.violation(cmd, environ=environ or {}, tool=tool), denied, cmd)

    def both(self, cmds, denied):
        self.check(cmds, denied)
        self.check(cmds, denied, self.OPTED)

    def test_shell_payload_denied(self):
        call = "\"npx --call='" + self.C + "'\""
        self.both([head + call for head in (
            "bash -c ", "bash -lc ", "bash -o pipefail -c ", "cmd /c ", "eval ", "pwsh -Command ", "pwsh --command ",
            "env -S ", "env -S", "env -iS ", "env --split-string ", "env --split-string=",
        )] + [
            "bash -c 'npx --call=\"" + self.C + "\"'",
            "env -S \"npx --call='cargo\\_run\\_--\\_click\\_1\\_2'\"",
        ], True)

    def test_nested_word_denied(self):
        self.both([
            "npx -c 'npx --call=\"" + self.C + "\"'",
            "npx -c \"npx --call='" + self.C + "'\"",
            "npx --call='npx --call=\"" + self.C + "\"'",
        ], True)

    def test_quoted_path_denied(self):
        debug = '"C:/x y/target/debug/ai-cu.exe" click 1 2'
        self.both([head + "'" + self.CARGO + "'" for head in (
            "npx -c ", "bash -c ", "eval ", "cmd /c ", "env -S ", "env --split-string ",
        )] + [
            "npx -c '" + debug + "'",
            "bash -c '" + debug + "'",
            "env -S '\"C:/x y/cargo.exe\"\\_run\\_--\\_click'",
        ], True)

    def test_rejoined_words_denied(self):
        """`cmd /c` や wsl に複数の語を渡す形。語ごとの引用符を残して繋ぐ。"""
        self.both([
            "cmd /c npx --call='" + self.C + "'",
            'cmd /c npx "--call=' + self.C + '"',
            "wsl npx --call='" + self.C + "'",
            "cmd /c " + self.CARGO,
            'cmd /c "C:/x y/target/debug/ai-cu.exe" click 1 2',
        ], True)

    def test_option_shapes_denied(self):
        C = self.C
        self.both([
            "npm --call='" + C + "' exec",
            "npm --call='" + self.D + "' exec",
            "npm -c '" + C + "' exec",
            "npx --a.b='" + C + "'",
            "npx --a:b='" + C + "'",
            "npx -Command:'" + C + "'",
        ], True)

    def test_release_needs_opt_in(self):
        cmds = ["bash -c '\"" + ROOT.replace("\\", "/") + "/" + self.REL + "\" click 1 2'"]
        self.check(cmds, True)
        self.check(cmds, False, self.OPTED)
        self.both(["bash -c '\"C:/x y/" + self.REL + "\" click 1 2'"], True)  # 別の場所の release は opt-in でも止まる (D-219)

    def test_still_denied(self):
        self.both([
            "bash -c \"npx -c '" + self.C + "'\"",
            "bash -c \"npx --call='" + self.D + "'\"",
            'npx "-c' + self.C + '"',
            "npx --call='" + self.CARGO + "'",
            "env -S'" + self.CARGO + "'",
            "env --split-string='" + self.CARGO + "'",
            # エスケープした引用符 (エスケープの読みが読む) と、継ぎ足した引用符
            'bash -c "npx --call=\\"' + self.C + '\\""',
            'bash -c "\\"C:/x y/cargo.exe\\" run -- click 1 2"',
            "bash -c 'npx --call='\"'\"'" + self.C + "'\"'\"''",
        ], True)

    def test_stricter_denied(self):
        """厳しくなる側: 下位コマンドと同じ字の語が後ろにある道具の、前の引数の文 (`x` は npm exec の別名)。新しく読めた中身が、
        直に書けば opt-in の有無によらず止まる段 (start、コードの文字列の実行器) のとき。下位コマンドの前に繋いだ release の実入力。"""
        start = "start " + self.REL + " shot"
        node = '"C:/x y/node.exe" -e "x(1)" ' + self.REL + " shot"
        self.both([
            "npm --title='" + self.C + "' run x",
            "bash -c \"npx --call='" + start + "'\"",
            "bash -c '" + node + "'",
            "cmd /c " + node,
            "npm --call='" + start + "' exec",
            "npm --title='" + start + "' run x",
            "npx --a.b='" + start + "'",
            "npm --call='" + self.REL + " click 1 2' exec",
        ], True)

    def test_allowed(self):
        self.both([
            "bash -c \"npx --call='cargo test'\"",
            "bash -c \"npx --call='cargo run -- shot'\"",
            "bash -c '\"C:/x y/cargo.exe\" run -- shot'",
            "bash -c '\"C:/x y/" + self.REL + "\" shot'",
            "bash -c \"git commit -m '" + self.C + "'\"",
            "bash -c 'grep \"" + self.C + "\" f'",
            "eval 'echo \"" + self.C + "\"'",
            "wsl grep '" + self.C + "' f",
            "npm -c '" + self.C + "' test",
            "npx prettier --a:b='docs cargo'",
            'npx tool "--title=fix: cargo run fails"',
            "npm --call='" + self.REL + " shot' exec",
            "npx --a.b='" + self.REL + " shot'",
            # エスケープした引用符の中の文
            'bash -c "echo \\"' + self.C + '\\""',
            'bash -c "grep -rn \\"ai-cu click\\" docs"',
            'bash -c "git commit -m \\"ai-cu run fix\\""',
        ], False)

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "bash -c \"npx --a='" + "cargo x " * k + "'\"", 300),
            (lambda k: "cmd /c " + "npx --a='cargo x' " * k, 100),
            (lambda k: "bash -c \"npx --call='npx -c \\\"" + "cargo x " * k + "\\\"'\"", 200),
        ):
            with self.subTest(head=make(1)[:24]):
                assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="Bash"), n)


class ManifestPath(unittest.TestCase):
    """1 段のコマンドで、`cargo run --manifest-path <絶対パス>` が ai-cu でない別のクレートを指すなら、
    その引数を ai-cu の引数と読まない (D-165)。読めない・ai-cu らしい・workspace・相対は止める。"""

    MANIFESTS = {
        "probe": '[package]\nname = "tomlprobe"\n',
        "aicu": '[package]\nname = "ai-cu"\n',
        "aicu_us": '[package]\nname = "ai_cu"\n',
        "aicucli": '[package]\nname = "ai-cu-cli"\n',
        "binnamed": '[package]\nname = "x"\n\n[[bin]]\nname = "ai-cu"\npath = "src/main.rs"\n',
        "autobin": '[package]\nname = "x"\n',
        "ws": '[workspace]\nmembers = []\n\n[package]\nname = "x"\n',
        "broken": '[package\nname = "x"\n',
        "noname": '[package]\nversion = "0.1.0"\n',
        # ai-cu のライブラリを使う・ai-cu のソースを指すクレートは、別のクレートと見ない
        "dep": '[package]\nname = "x"\n\n[dependencies]\nai_cu = { path = "../aicu" }\n',
        "deprenamed": '[package]\nname = "x"\n\n[dependencies]\nfoo = { package = "ai-cu", path = "../aicu" }\n',
        "devdep": '[package]\nname = "x"\n\n[target.\'cfg(windows)\'.dev-dependencies]\nai-cu = "0.2"\n',
        "binoutside": '[package]\nname = "x"\n\n[[bin]]\nname = "foo"\npath = "../aicu/src/main.rs"\n',
        "binabs": '[package]\nname = "x"\n\n[[bin]]\nname = "foo"\npath = "C:/elsewhere/main.rs"\n',
        "bindriverel": '[package]\nname = "x"\n\n[[bin]]\nname = "foo"\npath = "C:main.rs"\n',
        # 手元で中身を確かめられない依存 (path・git・workspace から継ぐ) と patch / replace は止める側
        "pathdep": '[package]\nname = "x"\n\n[dependencies]\nfoo = { path = "vendor/foo" }\n',
        "gitdep": '[package]\nname = "x"\n\n[dependencies]\nfoo = { git = "https://example.invalid/foo" }\n',
        "wsdep": '[package]\nname = "x"\n\n[dependencies]\nfoo = { workspace = true }\n',
        "patched": '[package]\nname = "x"\n\n[patch.crates-io]\nfoo = { version = "1" }\n',
    }

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d165m-")
        cls.t = cls.tmp.replace("\\", "/")
        for name, body in cls.MANIFESTS.items():
            os.makedirs(os.path.join(cls.tmp, name))
            with open(os.path.join(cls.tmp, name, "Cargo.toml"), "w", encoding="utf-8") as f:
                f.write(body)
        _touch(os.path.join(cls.tmp, "autobin", "src", "bin", "ai-cu.rs"))

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def m(self, name):
        return f"{self.t}/{name}/Cargo.toml"

    def allowed(self):
        p = self.m("probe")
        return [
            f"cargo run -q --manifest-path {p} -- x.toml",
            f"cargo run -q --manifest-path={p} -- click 1,2",
            f"cargo -C {self.t} run --manifest-path {p} -- click 1,2",  # 絶対なので -C に左右されない
            f"cargo run --manifest-path {p} --bin tomlprobe -- click 1,2",  # 今も通る (target が別のもの)
            "cargo run -- shot --out x.png --region 0,0,10,10",  # `--` の前に位置引数が無い形は今までどおり
        ]

    def denied(self):
        p = self.m("probe")
        root = ROOT.replace("\\", "/")
        out = [f"cargo run --manifest-path {self.m(n)} -- click 1,2" for n in self.MANIFESTS if n != "probe"]
        return out + [
            f"cargo run --manifest-path {self.t}/no-such/Cargo.toml -- click 1,2",
            f"cargo run --manifest-path {root}/Cargo.toml -- click 1,2",
            "cargo run --manifest-path probe/Cargo.toml -- click 1,2",  # 相対
            f"cp x y && cargo run --manifest-path {p} -- click 1,2",  # 繋ぎがある
            f'bash -c "cargo run --manifest-path {p} -- click 1,2"',  # シェルの中
            f"cargo run --manifest-path {p} --bin ai-cu -- click 1,2",  # target の判定が先
            # cargo run は最初の位置引数より後の語をすべてプログラムに渡す: 後ろのオプションは cargo のものではない
            f"cargo run click 1,2 --manifest-path {p}",
            f"cargo run click 1,2 --manifest-path={p}",
            "cargo run click 1,2 --bin xtask",
            "cargo run click 1,2 -p other",
            # -p の値をくっつけた形と --package も target として読む
            f"cargo run --manifest-path {p} -pai-cu -- click 1,2",
            f"cargo run --manifest-path {p} -p=ai-cu -- click 1,2",
            f"cargo run --manifest-path {p} --package ai-cu -- click 1,2",
            # 位置引数が `--` より前にあれば、cargo は `--` ごと後ろをプログラムに渡す
            "cargo run click 1,2 -- shot",
            "cargo run -q click -- windows",
        ]

    def test_one_word_command_is_not_relaxed(self):
        # 別のクレートの緩めは直に書いた 1 段だけ: 道具に 1 語で渡すと、シェルの中と同じに止まる (D-216)
        cmd = f"cargo run --manifest-path {self.m('probe')} -- a"
        self.assertFalse(g.violation(cmd, environ={}), cmd)
        self.assertTrue(g.violation(f"npx -c '{cmd}'", environ={}), cmd)

    def test_lone_cr_is_a_statement_break_in_powershell(self):
        # PowerShell は単独の CR でも文を分けるので、1 段と数えない
        p = self.m("probe")
        for cmd in (f"cargo run --manifest-path {p}\rtarget/debug/ai-cu.exe run s.json",
                    f"cargo run --manifest-path {p} -- x\rtarget/debug/ai-cu.exe run s.json"):
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}, tool="PowerShell"), cmd)
                self.assertIsNotNone(g.decide(event(cmd, tool="PowerShell"), environ={}))

    def test_bin_dir_form_is_ai_cu(self):
        d = os.path.join(self.tmp, "bindir")
        os.makedirs(os.path.join(d, "src", "bin", "ai-cu"))
        with open(os.path.join(d, "Cargo.toml"), "w", encoding="utf-8") as f:
            f.write('[package]\nname = "x"\n')
        self.assertTrue(g.violation(f"cargo run --manifest-path {self.m('bindir')} -- click 1,2", environ={}))

    def test_allowed(self):
        for cmd in self.allowed():
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ={}), cmd)

    def test_denied(self):
        for cmd in self.denied():
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd, environ={}), cmd)


class MemberLaunch(unittest.TestCase):
    """PowerShell のメンバーの参照 (`$x.Exe`、`$x['exe']`) は、段の頭の式 (`{ $_.Name -eq 'move' }`) でだけ外し、`&`・`.`・
    launcher の後ろと引数の位置では、変数の語と同じに読む (D-218)。"""

    D = "target/debug/ai-cu.exe click 1 2"
    OPTED = {g.OPT_IN_ENV: "1"}

    def check(self, cmds, denied, tools=("PowerShell",), envs=None):
        for cmd in cmds:
            for tool in tools:
                for env in envs or ({}, self.OPTED):
                    with self.subTest(tool=tool, cmd=cmd, opted=bool(env)):
                        self.assertEqual(g.violation(cmd, environ=env, tool=tool), denied, cmd)

    def test_call_denied(self):
        self.check([
            "& $cfg.Exe click 1 2",
            "&$cfg.Exe click 1 2",
            "& ${x}.Exe click 1 2",
            "& $x.Tools.Exe click 1 2",
            "& $x.'Exe' click 1 2",
            "& $env:X.Y click 1 2",
            "& $x.Exe --config t.toml click 1 2",
            "& $x.Exe run a.json",
            "& $x.Exe " + self.D,
            "& $x.Python c.py target/debug/ai-cu.exe mcp",
            "$r = & $x.Exe click 1 2",
            "ls | & $x.Exe click 1 2",
            "if ($a) { & $x.Exe click 1 2 }",
            "cd x; & $x.Exe click 1 2",
            "cd x && & $x.Exe click 1 2",
            "& $x.Exe click 1 2 2>&1",
        ], True)

    def test_dot_and_launcher_denied(self):
        self.check([
            ". $x.Exe click 1 2",
            ". ${x}.Exe click 1 2",  # `${x}` と `$( )` の形は、読み飛ばした語 (_segment_reading の h) として読む
            "$r = . $x.Exe click 1 2",
            "sudo $x.Exe click 1 2",
            "sudo ${x}.Exe click 1 2",
            "env $(cat p).Exe click 1 2",
            "start $x.Exe click 1 2",
            "time $x.Exe click 1 2",
            "env -u A$B $x.Exe click 1 2",
            "echo x | xargs $x.Exe",
        ], True)

    def test_index_denied(self):
        self.check([
            "& $x[0] click 1 2",
            "& $cfg['exe'] click 1 2",
            '& $cfg["my exe"] click 1 2',
            "& $cfg['a/b'] click 1 2",
            "& ${cfg}['a/b'] click 1 2",
            "& $x['a\\b'].Exe click 1 2",
            "& $x.Tools['a/b'].Exe click 1 2",
            "& $x[$y['a/b']] click 1 2",
            "& $x[$y['a']/b] click 1 2",
        ], True)

    def test_unbalanced_index_stays_denied(self):
        # Bash の `[` はただの字。閉じない `[` の後ろの区切りは区切りのまま (伏せると中身を読まなくなって緩む)
        self.check([
            "$x[/bash -c '" + self.D + "'",
            "$x[a/bash -c '" + self.D + "'",
            "$x[/npx -c '" + self.D + "'",
            "$x[/cargo $X",
        ], True, ("Bash", "PowerShell"))

    def test_argument_denied(self):
        self.check([
            "uv run $x.Exe click 1 2",
            "npx $x.Exe click 1 2",
            "python c.py $x.Exe click 1 2",
            "cargo $x.Sub -- click 1 2",
            "find . -exec $x.Exe click 1 2 \\;",
            "find . -exec $x.Exe click 1 2 {} +",
            "find . -exec $x.Exe c.py {} + target/debug/ai-cu.exe click 1 2 \\;",
            "find . -exec $PY c.py $x.Exe click 1 2 \\;",
            "find . -name python.exe -exec {} c.py $x.Exe click 1 2 \\;",
        ], True)

    def test_payload_denied(self):
        self.check([
            "pwsh -c '& $x.Exe click 1 2'",
            "iex '& $x.Exe click 1 2'",
            "pwsh -c $x.Exe click 1 2",
            "pwsh -Command $x.Exe click 1 2",
            "pwsh -ExecutionPolicy Bypass -Command $x.Exe click 1 2",
            "iex $x.Exe click 1 2",
            # 中身の頭が素の変数でも、値が起動先なので後ろの参照は引数
            "pwsh -c $PY c.py $x.Exe click 1 2",
            "pwsh -ExecutionPolicy Bypass -c $PY c.py $x.Exe click 1 2",
            "iex $PY c.py $x.Exe click 1 2",
        ], True, ("Bash", "PowerShell"))

    def test_empty_payload(self):
        # 中身の語が無くても例外を出さない (hook の例外は止めない側に倒れる)
        self.check(["pwsh", "pwsh -c", "pwsh -Command --", "pwsh -ExecutionPolicy Bypass -Command", "iex", "bash -c",
                    "find . -exec", "find . -exec \\;"], False, ("Bash", "PowerShell"))

    def test_settled_denied(self):
        self.check(["& $x.Python c.py target/debug/ai-cu.exe (echo click) 1 2"], True)

    def test_settled_allowed(self):
        # 確かな部分の読み直しでも、頭が & の後ろの参照だと分かる (サブコマンドは読み取り)
        self.check([
            "& $x.Python c.py target/debug/ai-cu.exe shot (echo x)",
            "& $x.Python c.py target/debug/ai-cu.exe validate (Get-Item a)",
        ], False)

    def test_release_needs_opt_in(self):
        cmd = ["& $x.Python c.py target/release/ai-cu.exe click 1 2"]
        self.check(cmd, True, envs=({},))
        self.check(cmd, False, envs=(self.OPTED,))

    def test_directory_allowed(self):
        self.check([
            "& $x.Dir\\bin\\go.exe run .",
            "& $x['d']/bin/go.exe run .",
            "& $x.Dirs[0]\\bin\\go.exe run .",
            "& $x[0].Dir\\gradlew.bat run",
            ". $x[0]/lib.ps1 run",
            "python c.py $x[0]/a.txt run",
            "pwsh -c '& $P/bin/go.exe run .'",
            "pwsh -File $PSScriptRoot/x.ps1 run",
            "pwsh -File $PSScriptRoot\\x.ps1 build",
        ], False)

    def test_expression_allowed(self):
        self.check([
            "Get-Item x | Where-Object { $_.Name -eq 'move' }",
            "ls | ? { $_.Name -eq 'run' -or $_.Kind -eq 'click' }",
            "$x.Run()",
            "$x.Name -eq 'run'",
            "$ok = $x.Name -eq 'run'",
            "$a = 1; $x.Name -eq 'move'",
            "if ($x.Name -eq 'run') { echo a }",
            "& { $_.Name -eq 'move' }",
            # 頭が変数の式の、2 つ目からの参照と、読み飛ばす語 (`${x}`) が頭の式
            "ls | Where-Object { $kind -eq 'foo' -and $_.Name -eq 'run' }",
            "$ok = $a -eq 'x' -and $x.Name -eq 'run'",
            "$_ -match 'foo' -and $x.Name -eq 'move'",
            "${a} -eq 'x' -and $x.Name -eq 'run'",
            "${x}.Name -eq 'run'",
            "${x}.Kind -eq 'foo' -and $x.Name -eq 'run'",
            "pwsh -c '$_.Name -eq \"move\"'",
            "pwsh -c '$kind -eq \"foo\" -and $_.Name -eq \"run\"'",
            "pwsh -c $x.Exe",
            "find . -exec $x.Exe shot \\;",
            "& $x.Exe",
            "& $x.Exe shot",
            "& $x.Exe validate a.json",
            "& $x.Exe build",
            ". $x.Profile",
            "python c.py $x.Name",
            "cargo test $x.Name",
            "echo $x.Name run",
        ], False)

    def test_stricter_denied(self):
        # 起動先が字面で決まらない頭の偽陽性 (`& $npm run build` と同じ族)。D-218 の厳しくなる側
        self.check([
            "& $npm.Source run build",
            "& $x.Exe cp target/debug/ai-cu.exe dist/",
            "python tool.py $x.Name run",
            "cargo $x.Sub",
            "cargo -p $x.Name test",
            "! $x.Enabled -eq 'run'",
            "$a && $x.Name -eq 'run'",
            "pwsh -c $x.Name -eq 'run'",
            "pwsh -c $kind -eq 'foo' -and $_.Name -eq 'run'",
            # シェルの中身のエスケープの読みが `\` を落とす (拡張子の無い `& $P\bin\go run .` は前から止まる)
            "pwsh -c '& $P\\bin\\go.exe run .'",
            "pwsh -c '. $PSScriptRoot\\lib.ps1 run'",
            "pwsh -c '& $x.Dir\\bin\\go.exe run .'",
            "pwsh -c '& \"$env:ProgramFiles\\Docker\\docker.exe\" run hello-world'",
            "pwsh -File $PSScriptRoot\\x.ps1 run",
            "pwsh -File $x.Path run",
            "pwsh $x.Path run",
        ], True)
        self.check(["$cfg['a/b'] click 1 2"], True, ("Bash",))

    def test_stays_fast(self):
        D = self.D
        for make, n in (
            (lambda k: "& $x.Exe " * k + D, 3000),
            (lambda k: "& $x['a/b'] " * k + D, 3000),
            (lambda k: "& $x" + ".a[0]" * k + " " + D, 20000),
        ):
            with self.subTest(head=make(1)[:16]):
                self.assertTrue(assert_scales_linearly(self, lambda k: g.violation(make(k), environ={}, tool="PowerShell"), n))


class ReleaseOptIn(unittest.TestCase):
    """検証済みの release ビルドのパスからの実入力は、利用者が opt-in したセッションでだけ通す (D-051)。"""

    OPTED = {g.OPT_IN_ENV: "1"}
    TOP, WIN = ROOT.replace("\\", "/"), ROOT.replace("/", "\\")
    CASES = [
        "target/release/ai-cu.exe run a.json",
        "target/release/ai-cu run a.json",
        TOP + "/target/release/ai-cu.exe run docs/manual-check/sample.json",
        '& "' + WIN + r'\target\release\ai-cu.exe" run a.json',
        r"& .\target\release\ai-cu.exe run a.json; $LASTEXITCODE",
        "Start-Sleep -Seconds 4; target/release/ai-cu.exe run a.json; echo exit=$?",
        "target/release/ai-cu.exe --config=target/t.toml run a.json",
        "bash -c 'target/release/ai-cu.exe run a.json'",
        "target/release/ai-cu.exe key ctrl+s",
        # 手順 38 (a) の形 (D-157)
        r"printf '一行目\n二行目' | target/release/ai-cu.exe clipboard -",
        # MCP サーバー (D-055) と、python の客を通した release の起動 (手順 19)
        "target/release/ai-cu.exe mcp",
        TOP + "/target/release/ai-cu.exe mcp",
        "python docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp -- docs/manual-check/mcp-requests.jsonl --timeout 30",
        "python -I docs/manual-check/mcp_client.py target/release/ai-cu.exe --config=target/t.toml mcp -- x.jsonl",
    ]
    # 引用符の無い `\` の絶対のパス。PowerShell では根の release で、Bash では `\` が消えて起動できない字なので止まる (D-219)
    UNQUOTED = "python " + WIN + r"\docs\manual-check\mcp_client.py " + WIN + r"\target\release\ai-cu.exe mcp -- x.jsonl"

    def test_unquoted_backslash_path(self):
        self.assertFalse(g.violation(self.UNQUOTED, environ=self.OPTED, tool="PowerShell"))
        self.assertTrue(g.violation(self.UNQUOTED, environ={}, tool="PowerShell"))
        self.assertTrue(g.violation(self.UNQUOTED, environ=self.OPTED, tool="Bash"))

    def test_allowed_when_opted_in(self):
        for cmd in self.CASES:
            with self.subTest(cmd=cmd):
                self.assertFalse(g.violation(cmd, environ=self.OPTED), cmd)
                self.assertIsNone(g.decide(event(cmd), environ=self.OPTED))

    def test_denied_without_opt_in(self):
        for env in ({}, {g.OPT_IN_ENV: ""}, {g.OPT_IN_ENV: "  "}):
            for cmd in self.CASES:
                with self.subTest(cmd=cmd, env=env):
                    self.assertTrue(g.violation(cmd, environ=env), cmd)
                    self.assertIsNotNone(g.decide(event(cmd), environ=env))

    def test_inline_assignment_in_command_does_not_opt_in(self):
        cmd = "AI_CU_MANUAL_CHECK=1 target/release/ai-cu.exe run a.json"
        self.assertTrue(g.violation(cmd, environ={}), cmd)

    def test_opt_in_does_not_widen_other_builds_or_config_writes(self):
        for cmd in (
            "target/debug/ai-cu.exe run a.json",
            "cargo run --release -- run a.json",
            "ai-cu run a.json",
            "& $exe run a.json",
            "target/release/ai-cu.exe config set allow.keys x",
            "target/debug/ai-cu.exe mcp",
            "cargo run --release -- mcp",
            "python docs/manual-check/mcp_client.py target/debug/ai-cu.exe mcp -- x.jsonl",
            "python docs/manual-check/mcp_client.py $cu mcp -- x.jsonl",
            "python docs/manual-check/mcp_client.py target/release/ai-cu.exe config set a b -- x.jsonl",
            "target/release/ai-cu.exe --config show config set a b",  # D-164
        ):
            with self.subTest(cmd=cmd):
                self.assertTrue(g.violation(cmd, environ=self.OPTED), cmd)


class ReleaseLocation(unittest.TestCase):
    """実入力を通す release は、リポジトリの根の target/release のものだけ (D-219)。"""

    OPT = {g.OPT_IN_ENV: "1"}
    TOP = ROOT.replace("\\", "/")
    WIN = TOP.replace("/", "\\")
    MSYS = "/" + TOP[0].lower() + TOP[2:]
    REL = "target/release/ai-cu.exe"
    B, P = "Bash", "PowerShell"

    def denied(self):
        B, P, TOP, WIN, REL, act = self.B, self.P, self.TOP, self.WIN, self.REL, self.REL + " click 1 2"
        here = [
            # 別の場所のコピー
            (B, "/tmp/x/" + act), (B, "C:/x/" + act), (P, '& "C:\\x\\target\\release\\ai-cu.exe" click 1 2'), (B, "x/" + act),
            (B, "../elsewhere/" + act), (B, "~/" + act), (B, "/" + act), (B, "//server/share/" + act), (P, self.MSYS + "/" + act),
            (B, "python c.py /tmp/x/" + REL + " mcp"), (B, "'D:/my dir'/" + act), (B, "'" + TOP + "'/" + act),
            # 場所が字面で決まらない
            (B, '"$(pwd)"/' + act), (B, "$X/" + act), (B, "D=" + TOP + '; "$D/' + REL + '" click 1 2'), (B, "$X/../" + act),
            (B, '"$(dirname x)/../' + REL + '" click 1 2'), (B, "~/../" + act), (P, "& $x\\..\\target\\release\\ai-cu.exe click 1 2"),
            # 区切りの混ざったパスと、Bash の引用符の無い `\` (消えて別の名前になる)
            (P, ".\\target/release/ai-cu.exe click 1 2"), (B, ".\\target/release/ai-cu.exe click 1 2"), (B, "target\\release/ai-cu.exe click 1 2"),
            (B, WIN + "\\target\\release\\ai-cu.exe click 1 2"), (P, '& "' + WIN + "/" + REL + '" click 1 2'),
            (P, "cmd /c '" + WIN + "\\target\\release\\ai-cu.exe click 1 2'"),
            # 閉じる引用符の前の空白 (語の返し方を変えると、起動が見えなくなって通る)
            (B, '"C:\\x/' + REL + ' " click 1 2'), (P, '& "' + WIN + "/" + REL + ' " click 1 2'),
            # 根でない所への移動がある相対のパス
            (B, "cd /tmp/x && " + act), (B, "cd>/dev/null /tmp/x; " + act), (B, "cd docs && " + act), (B, "cd .. && " + act), (P, "cd..; " + act), (P, "cd \\; " + act), (B, "cd && " + act),
            (B, "cd $D && " + act), (B, "cd " + TOP + " && cd /tmp && " + act), (B, "bash -c 'cd /tmp/x; " + act + "'"), (B, "pushd /tmp; " + act),
            (P, "Set-Location C:\\x; " + act), (B, "\\cd /tmp/x && " + act), (B, 'cd "' + TOP + '"/docs && ' + act), (B, "cd " + TOP + '"/docs" && ' + act),
            (B, 'cd "' + TOP + '"$X && ' + act), (B, "cd " + TOP + "`echo /docs` && " + act), (B, "cd " + TOP + "/$(echo docs) && " + act),
            (B, "cd " + TOP + "/$X/.. && " + act),
            # 順番とサブシェルは見ない。ヒアドキュメントの本文の cd も数える (絶対のパスで書けば通る)
            (B, "(cd docs && ls); " + act), (B, act + "; cd /tmp"), (B, "cat <<EOF\ncd /tmp\nEOF\n" + act),
        ]
        return [(t, ROOT, c) for t, c in here] + [
            (B, "C:/x", act), (B, TOP + "/docs", "./" + act), (B, "C:/x", "cd " + TOP + " && " + act), (B, "C:/x", "cd " + TOP + " & " + act),
            (B, "C:/x", "cd " + TOP + " && true & " + act), (B, "C:/x", act + "; cd " + TOP),
        ]

    def allowed(self):
        B, P, TOP, WIN, REL, act = self.B, self.P, self.TOP, self.WIN, self.REL, self.REL + " click 1 2"
        here = [
            (B, act), (B, "./" + act), (P, "& .\\target\\release\\ai-cu.exe click 1 2"), (B, TOP + "/x/../" + act),
            (B, "cd " + TOP + " && " + act), (B, 'cd "' + TOP + '" && ' + act), (B, "cd '" + WIN + "' && " + act), (B, "cd '" + TOP + "/' ; " + act),
            (B, "cd " + self.MSYS + " && s=$(date +%s); " + act), (B, "cd -- " + TOP + " && " + act), (B, "cd " + TOP + " >/dev/null && " + act),
            (B, "cd " + TOP + " > /dev/null 2>&1; " + act), (B, "cd " + TOP + " # x y\n" + act),
            (P, "cd " + WIN + "; " + act), (P, 'Set-Location -LiteralPath "' + WIN + '"; ' + act),
            (P, 'powershell -Command "cd ' + WIN + '; .\\target\\release\\ai-cu.exe click 1 2"'),
            # 移動ではない cd の字
            (B, REL + ' type "cd foo"'), (B, 'printf "cd x" | ' + REL + " clipboard -"), (B, act + " # cd x"), (B, "cd " + TOP + " && " + REL + ' type "cd foo"'),
            # 絶対のパスは移動に左右されない
            (B, "cd /tmp && " + TOP + "/" + act), (B, TOP + "/" + act + "; cd /tmp"),
        ]
        return [(t, ROOT, c) for t, c in here] + [
            (B, None, act), (B, WIN.lower(), act), (B, TOP.upper(), act), (B, TOP + "/docs", "../" + act), (B, "C:/x", TOP + "/" + act),
            (B, "C:/x", self.MSYS + "/" + act), (P, "C:/x", '& "' + WIN + '\\target\\release\\ai-cu.exe" click 1 2'),
            (B, "C:/x", "python " + TOP + "/docs/manual-check/mcp_client.py " + TOP + "/" + REL + " mcp -- x.jsonl"),
        ]

    def check(self, cases, environ, want):
        for tool, cwd, cmd in cases:
            with self.subTest(tool=tool, cwd=cwd, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ=environ, tool=tool, cwd=cwd), want, cmd)

    def test_other_place_denied(self):
        self.check(self.denied(), self.OPT, True)
        self.check(self.denied(), {}, True)

    def test_root_allowed(self):
        self.check(self.allowed(), self.OPT, False)
        self.check(self.allowed(), {}, True)

    def test_reads_stay_allowed(self):
        for args in ("shot", "validate a.json", "run a.json --dry-run"):
            cases = [(self.B, "C:/x", p + self.REL + " " + args) for p in ("", "/tmp/x/", '"$(pwd)"/', "cd /tmp && ")]
            self.check(cases, self.OPT, False)
            self.check(cases, {}, False)

    def test_event_cwd(self):
        cmd = self.REL + " click 1 2"
        self.assertIsNone(g.decide(event(cmd), environ=self.OPT))
        self.assertIsNone(g.decide({**event(cmd), "cwd": self.WIN}, environ=self.OPT))
        self.assertIsNotNone(g.decide({**event(cmd), "cwd": "C:\\x"}, environ=self.OPT))
        self.assertIsNotNone(g.decide({**event("ai-cu click 1 2"), "cwd": 5}, environ=self.OPT))  # 例外は止めない側に倒れる

    def test_stays_fast(self):
        act = self.REL + " click 1 2"
        for make, n in (
            (lambda k: ("cd " + self.TOP + "; ") * k + act, 2000),
            (lambda k: "cd " * k + "; " + act, 20000),
            (lambda k: ("/tmp/x/" + self.REL + " ") * k, 3000),
        ):
            with self.subTest(head=make(1)[-40:]):
                assert_scales_linearly(self, lambda k: g.violation(make(k), environ=self.OPT, tool="Bash"), n)


class Subagent(unittest.TestCase):
    """サブエージェント (入力に agent_id がある) の実入力と、実入力のテストを止める (D-219)。"""

    OPT = {g.OPT_IN_ENV: "1"}
    REL = "target/release/ai-cu.exe"
    TOP = ROOT.replace("\\", "/")
    B, P = "Bash", "PowerShell"

    def ignored(self):
        B, P = self.B, self.P
        return [
            (B, "cargo test -- --ignored"), (P, "cargo test -- --ignored"), (B, "cargo test --test fixture_real -- --ignored --test-threads=1 > a.log 2>&1"),
            (B, "cargo test -- --ignored>a.log 2>&1"), (P, "cargo test -- --ignored>>a.log"), (B, "python scripts/verify.py --ignored>a.log 2>&1"),
            (B, "cargo t -- --include-ignored"), (B, "cargo +stable --locked test -- '--ignored'"), (B, "timeout 600 cargo test -- --ignored"),
            (B, "bash -c 'cargo test -- --ignored'"), (B, "X=1 cargo.exe test -- --ignored"), (B, "cargo build && cargo test -- --ignored"),
            (B, 'cargo test -- --ignored "$(cat f)"'), (B, "python scripts/verify.py --ignored"), (B, "python scripts/verify.py --ignored --continue > a.log 2>&1"),
            (B, "python -B " + self.TOP + "/scripts/verify.py --timeout 5 --ign"), (P, "scripts\\verify.py --ignored"),
            (B, "target/debug/deps/fixture_real-0a1b.exe --ignored"), (P, "& .\\target\\debug\\deps\\fixture_real-0a1b.exe --include-ignored"),
        ]

    def allowed(self):
        B = self.B
        return [
            (B, "cargo test"), (B, "cargo test ignored"), (B, "cargo test -- --ignored --list"), (B, "cargo test; grep -- --ignored a.md"),
            (B, "cargo clippy --all-targets"), (B, "python scripts/verify.py"), (B, "python scripts/verify.py --jobs 2"),
            (B, "python scripts/test_verify.py --ignored"), (B, "grep -rn -- --ignored scripts/verify.py"), (B, "echo cargo test -- --ignored"),
            (B, "git log --grep='cargo test -- --ignored'"), (B, "target/debug/deps/fixture_real-0a1b.exe"),
            (B, self.REL + " shot"), (B, self.REL + " validate a.json"), (B, self.REL + " run a.json --dry-run"),
        ]

    def decide(self, tool, cmd, environ, **extra):
        return g.decide({**event(cmd, tool), "cwd": ROOT, **extra}, environ=environ)

    def test_real_input_denied(self):
        for cmd in (self.REL + " click 1 2", self.TOP + "/" + self.REL + " run a.json", "python docs/manual-check/mcp_client.py " + self.REL + " mcp"):
            for env in ({}, self.OPT):
                with self.subTest(cmd=cmd, env=env):
                    self.assertIsNotNone(self.decide(self.B, cmd, env, agent_id="a1"))

    def test_ignored_denied(self):
        for tool, cmd in self.ignored():
            for env in ({}, self.OPT):
                with self.subTest(cmd=cmd, env=env):
                    self.assertIsNotNone(self.decide(tool, cmd, env, agent_id="a1"))

    def test_allowed(self):
        for tool, cmd in self.allowed():
            for env in ({}, self.OPT):
                with self.subTest(cmd=cmd, env=env):
                    self.assertIsNone(self.decide(tool, cmd, env, agent_id="a1"))

    def test_main_agent_unchanged(self):
        # agent_type は --agent で始めた主エージェントにも載るので、見分けに使わない
        for extra in ({}, {"agent_id": ""}, {"agent_id": None}, {"agent_type": "reviewer"}):
            for tool, cmd in self.ignored() + [(self.B, self.REL + " click 1 2")]:
                with self.subTest(cmd=cmd, extra=extra):
                    self.assertIsNone(self.decide(tool, cmd, self.OPT, **extra))

    def test_reason(self):
        def reason(environ, **extra):
            out = self.decide(self.B, self.REL + " config set a b", environ, **extra)
            return out["hookSpecificOutput"]["permissionDecisionReason"]

        for env in ({}, self.OPT):
            self.assertEqual(reason(env), g.REASON)
            self.assertEqual(reason(env, agent_id="a1"), g.REASON_SUBAGENT)
        self.assertNotIn(g.OPT_IN_ENV, g.REASON_SUBAGENT)  # サブエージェントに opt-in を勧めない
        for text in (g.REASON, g.REASON_SUBAGENT):
            text.encode("ascii")
            self.assertIn("write the subcommand literally", text)

    def test_state_does_not_leak(self):
        self.assertIsNotNone(self.decide(self.B, "cargo test -- --ignored", {}, agent_id="a1"))
        self.assertIsNone(self.decide(self.B, "cargo test", {}, agent_id="a1"))
        self.assertIsNotNone(self.decide(self.B, "cd /tmp; " + self.REL + " click 1 2", self.OPT))
        self.assertIsNone(self.decide(self.B, self.REL + " click 1 2", self.OPT))


class McpTools(unittest.TestCase):
    """サブエージェントが ai-cu の MCP の道具から打つ実入力を止める (D-267)。"""

    INPUT = ("click", "double_click", "drag", "move", "scroll", "type", "key", "run", "focus", "close", "resize", "minimize",
             "restore", "clipboard")

    def decide(self, name, args=None, **extra):
        ev = {"hook_event_name": "PreToolUse", "tool_name": "mcp__ai-cu__" + name, "tool_input": args or {}, "cwd": ROOT}
        return g.decide({**ev, **extra}, environ={g.OPT_IN_ENV: "1"})

    def test_subagent_real_input_denied(self):
        for name in self.INPUT + ("brand_new_tool",):  # 知らない道具は実入力とみなす
            for args in ({}, {"dry_run": False}, {"dry_run": "true"}):
                with self.subTest(name=name, args=args):
                    out = self.decide(name, args, agent_id="a1")
                    self.assertEqual(out["hookSpecificOutput"]["permissionDecisionReason"], g.REASON_MCP)

    def test_subagent_reading_and_dry_run_allowed(self):
        for name in g.MCP_READ_ONLY:
            with self.subTest(name=name):
                self.assertIsNone(self.decide(name, agent_id="a1"))
        for name in self.INPUT:
            with self.subTest(name=name):
                self.assertIsNone(self.decide(name, {"dry_run": True}, agent_id="a1"))

    def test_main_agent_is_untouched(self):
        for extra in ({}, {"agent_id": ""}, {"agent_id": None}, {"agent_type": "reviewer"}):
            for name in self.INPUT:
                with self.subTest(name=name, extra=extra):
                    self.assertIsNone(self.decide(name, **extra))

    def test_other_servers_are_untouched(self):
        ev = {"hook_event_name": "PreToolUse", "tool_name": "mcp__other__click", "tool_input": {}, "agent_id": "a1"}
        self.assertIsNone(g.decide(ev))

    def test_read_only_list_matches_the_binary(self):
        with open(os.path.join(ROOT, "src", "mcp.rs"), encoding="utf-8") as fh:
            body = re.search(r"READ_ONLY_TOOLS: \[&str; \d+\] = \[(.*?)\];", fh.read(), re.S).group(1)
        self.assertEqual(set(re.findall(r'"(\w+)"', body)), g.MCP_READ_ONLY)

    def test_reason_is_ascii_and_does_not_offer_opt_in(self):
        g.REASON_MCP.encode("ascii")
        self.assertNotIn(g.OPT_IN_ENV, g.REASON_MCP)


class Failure(unittest.TestCase):
    """判定が例外で落ちたとき、ai-cu か cargo の字があるコマンドだけを止める (D-267)。"""

    def run_main(self, ev):
        """violation を必ず落として main を通し、標準出力に書いた bytes を返す。"""
        stdin, stdout = mock.Mock(), mock.Mock()
        stdin.buffer.read.return_value = json.dumps(ev).encode("utf-8")
        with mock.patch.object(g, "violation", side_effect=RecursionError("x")), \
                mock.patch.object(g.sys, "stdin", stdin), mock.patch.object(g.sys, "stdout", stdout):
            g.main()
        return b"".join(c.args[0] for c in stdout.buffer.write.call_args_list)

    def test_named_commands_are_denied(self):
        for tool in g.TOOLS:
            for cmd in ("target/release/ai-cu.exe click 1 2", "target/release/deps/ai_cu.exe click 1 2", "cargo test", "AI-CU run a.json", 'car"go" run', "ai`-cu run", "ai\\-cu run"):
                with self.subTest(tool=tool, cmd=cmd):
                    out = json.loads(self.run_main({**event(cmd, tool), "cwd": ROOT}).decode("ascii"))
                    self.assertEqual(out["hookSpecificOutput"]["permissionDecision"], "deny")
                    self.assertEqual(out["hookSpecificOutput"]["permissionDecisionReason"], g.REASON_FAILURE)

    def test_other_commands_pass(self):
        # cwd にリポジトリの名前が入っていても、コマンドの字だけで決める
        for cmd in ("git status", "ls docs", "python a.py"):
            with self.subTest(cmd=cmd):
                self.assertEqual(self.run_main({**event(cmd), "cwd": "C:/x/ai-cu"}), b"")

    def test_odd_events_pass(self):
        for ev in (3, [], "ai-cu", None, {"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": ["ai-cu"]},
                   {"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": ["ai-cu"]}}):
            with self.subTest(ev=ev):
                self.assertEqual(self.run_main(ev), b"")


class ScalingCheck(unittest.TestCase):
    """速さの判定 (assert_scales_linearly) そのものを、偽の時計で確かめる (D-205)。"""

    def by_size(self, cost):
        # run(k) が時計を cost(k) だけ進める
        now = [0.0]

        def run(k):
            now[0] += cost(k)
            return k

        return run, lambda: now[0]

    def by_call(self, costs):
        # run を呼んだ回数ごとに、決めた量だけ時計を進める (小さい方 3 回、大きい方 1 回の順)
        now, calls = [0.0], iter(costs)

        def run(k):
            now[0] += next(calls)

        return run, lambda: now[0]

    def check(self, run, clock, n):
        return assert_scales_linearly(self, run, n, clock=clock)

    def test_linear_passes(self):
        self.check(*self.by_size(lambda k: k * 1e-4), 10000)  # 0.1 と 1.0、比 10

    def test_quadratic_fails_on_ratio(self):
        with self.assertRaisesRegex(AssertionError, "ratio: "):
            self.check(*self.by_size(lambda k: k * k * 1e-7), 10000)  # 0.1 と 10、比 100

    def test_slow_linear_fails_on_ceiling(self):
        with self.assertRaisesRegex(AssertionError, "ceiling: "):
            self.check(*self.by_size(lambda k: k * 1e-2), 3000)  # 3 と 30、比 10

    def test_returns_result_of_large_run(self):
        self.assertEqual(self.check(*self.by_size(lambda k: k * 1e-4), 10000), 10000)

    def test_small_side_has_a_floor(self):
        self.check(*self.by_call([0.01, 0.01, 0.01, 1.0]), 1000)  # 1.0 / 0.05 = 20 (下限が無ければ 100)

    def test_small_side_takes_minimum_of_three(self):
        # 外れ値を中の回に置く: 最小 (0.02 → 下限 0.05) なら比 60。最大・1 回目・最後・1 回だけの測りなら比 30 で通ってしまう
        with self.assertRaisesRegex(AssertionError, "ratio: "):
            self.check(*self.by_call([0.1, 0.02, 0.1, 3.0]), 1000)


class Events(unittest.TestCase):
    def test_other_tools_and_events_are_ignored(self):
        self.assertIsNone(g.decide({"hook_event_name": "PreToolUse", "tool_name": "Edit", "tool_input": {}}))
        self.assertIsNone(g.decide({"hook_event_name": "PostToolUse", "tool_name": "Bash",
                                    "tool_input": {"command": "ai-cu run a.json"}}))
        self.assertIsNone(g.decide({}))

    def test_missing_command_is_ignored(self):
        self.assertIsNone(g.decide({"hook_event_name": "PreToolUse", "tool_name": "Monitor", "tool_input": {}}))

    def test_reason_is_ascii(self):
        payload = g.decide(event("ai-cu run a.json"))
        reason = payload["hookSpecificOutput"]["permissionDecisionReason"]
        reason.encode("ascii")
        self.assertEqual(payload["hookSpecificOutput"]["permissionDecision"], "deny")

    def test_no_pathological_slowdown(self):
        # DYNAMIC_CALL の正規表現が、長い入力で二乗時間にならないこと
        assert_scales_linearly(self, lambda k: g.violation("& (" + "x" * k), 200000)


class Process(unittest.TestCase):
    """実際に stdin から JSON を渡して、終了コードと出力を確かめる。"""

    SCRIPT = os.path.join(HERE, "guard_real_input.py")

    def run_guard(self, raw_bytes, env=None):
        return subprocess.run([sys.executable, "-B", self.SCRIPT], input=raw_bytes, capture_output=True, timeout=20,
                              env=env)

    def test_release_real_input_needs_opt_in_in_process_env(self):
        raw = json.dumps(event("target/release/ai-cu.exe run a.json")).encode("utf-8")
        base = {k: v for k, v in os.environ.items() if k != g.OPT_IN_ENV}
        p = self.run_guard(raw, env=base)
        self.assertEqual(p.returncode, 0)
        self.assertIn(b"deny", p.stdout)
        p = self.run_guard(raw, env={**base, g.OPT_IN_ENV: "1"})
        self.assertEqual((p.returncode, p.stdout), (0, b""))

    def test_subagent_is_seen_in_stdin(self):
        # opt-in のある環境で、同じ release の実入力が、agent_id があるときだけ止まる (D-219)
        env = {**os.environ, g.OPT_IN_ENV: "1"}
        ev = {**event("target/release/ai-cu.exe run a.json"), "cwd": ROOT}
        p = self.run_guard(json.dumps(ev).encode("utf-8"), env=env)
        self.assertEqual((p.returncode, p.stdout), (0, b""))
        p = self.run_guard(json.dumps({**ev, "agent_id": "a1"}).encode("utf-8"), env=env)
        self.assertEqual(p.returncode, 0)
        self.assertIn(b"Subagents must not", p.stdout)

    def test_deny_json_and_exit_zero(self):
        raw = json.dumps(event("ai-cu run a.json")).encode("utf-8")
        p = self.run_guard(raw)
        self.assertEqual(p.returncode, 0)
        out = json.loads(p.stdout.decode("ascii"))
        self.assertEqual(out["hookSpecificOutput"]["permissionDecision"], "deny")

    def test_silent_when_allowed(self):
        p = self.run_guard(json.dumps(event("cargo test")).encode("utf-8"))
        self.assertEqual((p.returncode, p.stdout), (0, b""))

    def test_bom_is_tolerated(self):
        p = self.run_guard(b"\xef\xbb\xbf" + json.dumps(event("ai-cu run a.json")).encode("utf-8"))
        self.assertEqual(p.returncode, 0)
        self.assertIn(b"deny", p.stdout)

    def test_garbage_input_never_blocks(self):
        for raw in (b"", b"not json", b"\xff\xfe\x00"):
            with self.subTest(raw=raw):
                p = self.run_guard(raw)
                self.assertEqual((p.returncode, p.stdout), (0, b""))


class Wiring(unittest.TestCase):
    """settings.json の hook 設定が、実在するスクリプトを指し、実際に deny を返すこと。"""

    def setUp(self):
        with open(os.path.join(ROOT, ".claude", "settings.json"), encoding="utf-8") as fh:
            self.settings = json.load(fh)

    def test_opt_in_is_not_set_in_settings_env(self):
        # 利用者がシェルで設定する変数。settings.json に書くと AI が自分で opt-in できてしまう (D-051)
        self.assertNotIn(g.OPT_IN_ENV, self.settings.get("env", {}))
        self.assertNotIn("AI_CU_DEV_FORBID_REAL_INPUT", self.settings.get("env", {}), "D-051 で外した")

    def test_pretooluse_hook_points_at_this_script(self):
        entries = self.settings["hooks"]["PreToolUse"]
        guard = [e for e in entries for h in e["hooks"] if "guard_real_input.py" in h["command"]]
        self.assertEqual(len(guard), 1, "guard hook must be registered exactly once")
        matcher = guard[0]["matcher"]
        for tool in g.TOOLS:
            self.assertIn(tool, matcher.split("|"), tool + " must be covered by the hook matcher")
        self.assertIn(g.MCP_PREFIX + ".*", matcher.split("|"), "MCP の道具も見る (D-267)")
        command = [h["command"] for h in guard[0]["hooks"] if "guard_real_input.py" in h["command"]][0]
        self.assertIn("${CLAUDE_PROJECT_DIR}", command)
        script = command.split('"')[1].replace("${CLAUDE_PROJECT_DIR}", ROOT)
        self.assertTrue(os.path.isfile(script), script)
        p = subprocess.run([sys.executable, "-B", script], input=json.dumps(event("ai-cu run a.json")).encode(),
                           capture_output=True, timeout=20)
        self.assertEqual(p.returncode, 0)
        self.assertIn(b"deny", p.stdout)


class SegmentMemo(unittest.TestCase):
    """段の読みの結果を 1 回の判定の間だけ覚える (D-225)。覚えても判定は変わらない: 読みに渡す引数の違いと、判定ごとの
    作業ディレクトリ・サブエージェントの違いを混ぜない。"""

    REL = "target/release/ai-cu.exe click 1 2"
    OPTED = {g.OPT_IN_ENV: "1"}

    def test_same_segment_is_read_once(self):
        for name in ("_segment_invocations_text", "_settled_text"):
            calls, real = [], getattr(g, name)

            def spy(*args):
                calls.append(args)
                return real(*args)
            # 開きの前の起動は、確かな部分 (_settled) も読む。引用符の種類を混ぜて、段の分け方と語の読みを増やす
            cmd = "bash -c 'echo \"x\"; target/debug/ai-cu.exe shot $(date)'; " * 3
            with self.subTest(name=name), mock.patch.object(g, name, spy):
                g.violation(cmd, environ={}, tool="Bash")
                self.assertTrue(calls)
                self.assertEqual(len(calls), len(set(calls)))
                if name == "_segment_invocations_text":  # 段の番号は、先頭か後ろかだけにそろえて渡す
                    self.assertEqual({args[1] for args in calls}, {0, 1})

    def test_position_of_the_segment_is_kept_apart(self):
        # フォルダの緩めは先頭の段だけに当てる (D-192)。同じ字の後ろの段に、先頭の段の結果を使い回さない
        with tempfile.TemporaryDirectory() as tmp:
            folder = os.path.join(tmp, "ai-cu").replace("\\", "/")
            os.mkdir(folder)
            seg = "python c.py '" + folder + "' run"
            self.assertFalse(g.violation(seg + "; echo x", environ={}, tool="PowerShell"))
            self.assertTrue(g.violation(seg + ";" + seg, environ={}, tool="PowerShell"))

    def test_call_operator_is_kept_apart(self):
        # PowerShell の参照は、& の後ろでだけ起動先と読む (D-218)。同じ字の前の段は式。どちらも先頭の段にしない (鍵の番号で分かれる)
        seg = "$x.Exe click 1 2"
        self.assertFalse(g.violation("echo x;" + seg, environ={}, tool="PowerShell"))
        self.assertTrue(g.violation("echo x;" + seg + ";&" + seg, environ={}, tool="PowerShell"))

    def test_results_do_not_outlive_one_judgement(self):
        # 相対の release は作業ディレクトリで種類が変わり、移動と実入力のテストの印は判定ごとに立て直す (D-219)
        def judge(cmd, cwd=g.ROOT, subagent=False):
            return g.violation(cmd, environ=self.OPTED, tool="Bash", cwd=cwd, subagent=subagent)
        elsewhere = os.path.join(g.ROOT, "docs")
        self.assertEqual([judge(self.REL), judge(self.REL, elsewhere), judge(self.REL)], [False, True, False])
        moved = "cd docs; " + self.REL
        self.assertEqual([judge(moved), judge(self.REL), judge(moved)], [True, False, True])
        ignored = "cargo test -- --ignored"
        self.assertEqual([judge(ignored, subagent=True), judge(ignored), judge(ignored, subagent=True)], [True, False, True])


class ScriptVariables(unittest.TestCase):
    """値が 1 語の .py のパスだとコマンドの字面で決まる bash の変数は、python の引数の ai-cu のパスと読まない (D-241)。"""

    D = "target/debug/ai-cu.exe"

    def check(self, want, cases):
        for tool, cmd in cases:
            for env in ({}, {g.OPT_IN_ENV: "1"}):
                with self.subTest(tool=tool, cmd=cmd, env=env):
                    self.assertEqual(want, g.violation(cmd, environ=env, tool=tool), cmd)

    def test_known_script_is_allowed(self):
        self.check(False, [
            ("Bash", "B=C:/t/brk.py; python $B anchor && { cargo test > x.log 2>&1; echo $?; }; python $B restore; git -C D:/x/ai-cu status --short"),
            ("Bash", "cd D:/x/ai-cu && S=C:/t/S/ctx.py; export PYTHONIOENCODING=utf-8; python $S resize 200 150 docs/a.md | grep x"),
            ("Bash", 'S=C:/t/c.py && python "$S" run'),
            ("Bash", 'S="C:/t/c.py" && python $S run'),
            ("Bash", "S='t/c.pyw'\npython -B $S click 1 2"),
            ("Bash", "export S=t/c.py ; python $S run"),
            ("Bash", "S=a.py; python $S run; S=b.py; python $S run; echo ${S}"),
            ("Bash", "S=t/c.py; python d.py $S run"),  # 字面で d.py t/c.py run と書いたときと同じ
            ("Bash", "S=t/c.py; python -S $S run"),  # オプションの -S は変数の名前と数えない
            ("Monitor", "S=t/c.py; python $S run"),
            # 引数の . (今のフォルダ) は、ファイルを読み込む `. ファイル` ではない
            ("Bash", "S=c.py; python $S run; git add . && ls"),
            ("Bash", "S=c.py; python $S run; grep -rn x . | head; find . -name y; ls . 2>&1; ls ."),
        ])

    def test_unknown_value_is_denied(self):
        D = self.D
        self.check(True, [("Bash", c) for c in (
            "python $S restore",  # 文が無い
            "S=" + D + "; python c.py $S click 1 2",
            "S=c.py; S=" + D + "; python c.py $S click 1 2",  # どれかが .py でない
            "s=c.py; python c.py $S click 1 2",  # bash では別の変数
            'S="c.py ' + D + '"; python $S click 1 2',  # 引用しない参照は語に割れる
            'S="' + D + ' c.py"; python c.py $S click 1 2',
            "S=$X/c.py; python $S run",
            "S=c.py$X; python $S run",
            "S=c.py\\ " + D + "; python $S click 1 2",
            "S=(c.py " + D + "); python $S click 1 2",
            "S=c.py true; python c.py $S click 1 2",  # そのコマンドの環境だけを変える
            "S=c.py python c.py $S click 1 2",
            "S=c.py & python c.py $S click 1 2",  # サブシェルで走る
            "S=c.py | python c.py $S click 1 2",
            "S=c.py; S+=x; python $S run",
            "S=c.py; read S < f; python c.py $S click 1 2",
            "S=c.py; for S in " + D + "; do python c.py $S click 1 2; done",
            "f() { local S=$1; python c.py $S click 1 2; }; S=c.py; f " + D,
            "S=c.py; printf -v S %s " + D + "; python c.py $S click 1 2",
            "S=c.py; A=S; declare $A=" + D + "; python c.py $S click 1 2",
            "S=c.py; echo ${S:=x}; python $S run",
            "S=c.py; . ./env.sh; python c.py $S click 1 2",  # 名前が字面に出ない書き換え
            "S=c.py; if true; then . env.sh; fi; python c.py $S click 1 2",
            "S=c.py; . <(cat x); python c.py $S click 1 2",
            "S=c.py; . -- env.sh; python c.py $S click 1 2",
            "S=c.py; bash -c '. ./env.sh; python c.py $S click 1 2'",  # 引用符の直後
            "S=c.py; source env.sh; python c.py $S click 1 2",
            'S=c.py; eval "$(cat x)"; python c.py $S click 1 2',
            "S=c.py; T=x; python $T run",  # 別の変数
            "S=c.py; python ${S} run",  # 畳んだ読みで名前が消える (範囲の外)
            # 名前の端の読み (D-220) が引用符の対を逆に取り、python"$S" と読む (範囲の外)
            'S="c.py"; python "$S" run',
        )])

    def test_powershell_is_not_relaxed(self):
        D = self.D
        self.check(True, [
            ("PowerShell", "$S = 'c.py'; python $S run"),  # 範囲の外
            ("PowerShell", "S=c.py; python c.py $S click 1 2"),
            (None, "S=c.py; python c.py $S click 1 2"),
            ("PowerShell", "$p = 'a.py'; function Go($p) { python c.py $p click 1 2 }; Go " + D),
            ("Bash", "S=c.py; pwsh -c '$S = \"" + D + "\"; python c.py $S click 1 2'"),
        ])

    def test_later_launch_is_still_read(self):
        # 決まった変数は読み飛ばすだけで、後ろの ai-cu のパスと決まらない変数は今までどおり読む
        self.check(True, [
            ("Bash", "S=c.py; python $S " + self.D + " click 1 2"),
            ("Bash", "S=c.py; python $S $cu click 1 2"),
            ("Bash", "S=c.py; python $S restore; " + self.D + " click 1 2"),
            ("Bash", "S=c.py; $S click 1 2"),  # 段の頭の変数は変えない
        ])

    def test_value_does_not_outlive_one_judgement(self):
        self.assertFalse(g.violation("S=c.py; python $S run", environ={}, tool="Bash"))
        self.assertTrue(g.violation("python $S run", environ={}, tool="Bash"))

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "S=c.py; python " + "$S run " * k, 700),  # 同じ変数の繰り返し
            (lambda k: "".join("S%d=c.py; " % i for i in range(k)) + "python " + " ".join("$S%d run" % i for i in range(k)), 300),
        ):
            with self.subTest(cmd=make(2)):
                assert_scales_linearly(self, lambda k: self.assertFalse(g.violation(make(k), environ={}, tool="Bash")), n)


class PlainCommands(unittest.TestCase):
    """Bash の、全体が読むだけと字面で決まるコマンド (_read_plain) では、grep のパターンの中の ai-cu の字と、どの段の python に渡した
    ai-cu という名前のフォルダも、起動と読まない (D-269)。決まらない形は、今までどおり止める。"""

    P = r'"x(\"a\"\|ai-cu click 1 2\|y\")"'  # 引用符の対を決められず、\| の後ろが起動に見える

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d269-")
        t = cls.T = cls.tmp.replace("\\", "/")
        cls.F, cls.S = t + "/ai-cu", t + "/side/ai-cu"
        os.makedirs(cls.F)
        os.makedirs(cls.S)
        _touch(cls.S + ".exe")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def check(self, cases, denied, tools=("Bash", "Monitor")):
        for tool in tools:
            for cmd in cases:
                with self.subTest(tool=tool, cmd=cmd):
                    self.assertEqual(g.violation(cmd, environ={}, tool=tool), denied, cmd)

    def check_both(self, shapes, denied=True):
        """形の {} に、grep の段と、フォルダを渡す python の段 (先頭の段は D-192 が通すので、2 段目) を入れて見る。"""
        for shape in shapes:
            self.check([shape.replace("{}", "grep -o " + self.P + " f"), shape.replace("{}", "cd x; python c.py " + self.F + " mcp")], denied)

    def test_allowed(self):
        P, F = self.P, self.F
        self.check_both([
            "{}",
            "cd x; {}",
            "cd x && {} 2>/dev/null | head -5 | cut -c1-80; echo done",
            "{} 2>&1 | sort -k1,1 | uniq -c | tail -3 || echo ng",
            "{} > target/o.log 2>&1; echo $?; cat target/o.log",
            'O=x; mkdir -p "$O"; {} > "$O/i.json"; wc -l "$O/i.json"',
            "sed -n 1,3p f; {}\nls x",
            "git -C x diff --stat; {}; git log --oneline -5",
        ], False)
        self.check([
            f"grep --include=*.rs -rn {P} src",
            f"grep -n \\\n  {P} f",
            f"egrep {P} f || fgrep {P} g",
            r'grep -n "contains(\"ai-cu \")\|\"ai-cu \"\|\`ai-cu" src/a.rs | head -8',
            r'grep -on "\`ai-cu [a-z-]* [^\`]*--title\`" src/a.md | wc -l',
            f'S="a b"; PYTHONIOENCODING=utf-8 python "$S/c.py" "$S" "{F}" 1',
            f'X=b; grep {P} "a/$X" \'$X\' x$ a\\\'b \\$X \'*.rs\' "[a-z]" src/*.rs --include=*.rs',
        ], False)

    def test_other_tools_are_not_relaxed(self):
        self.check([f"grep -n {self.P} f", f"cd x; python c.py {self.F} mcp"], True, tools=("PowerShell", None))

    def test_unknown_commands(self):
        T, F = self.T, self.F
        self.check_both([
            # 表に無い道具
            f"cp a {F}.exe; {{}}", "bash x.sh; {}", "$X a; {}", f"curl -o {F}.exe u; {{}}", f"cat a | tee {F}.exe; {{}}", "git checkout x; {}",
            "{} | bash", "{} | head -1 | sh", "{} | xargs -I_ bash -c _", "{} | tee x.sh", "{}; bash x.sh", 'echo a; {}; bash -c "$_"',
            f"printf -v 'a[$(cp a {F}.exe)]' x; {{}}",
            # 複合コマンドの外側が、中の出力を走らせる
            "for i in 1; do\n{}\ndone | bash", "if true; then\n{}\nfi | sh", "while true; do\n{}\nbreak\ndone > x.sh",
            # 名前の付け替え
            "alias grep=eval; {}", "\\alias grep=eval\n{}", "builtin hash -p /bin/bash grep; {}", ". ./env.sh; {}", "source e; {}", "exec > x.sh; {}",
            "export PATH=/e; {}", "BASH_CMDS[grep]=/bin/bash; {}", 'function grep if eval "$1"; then true; fi; {}', 'grep() { eval "$1"; }; {}',
            # 道具の動きを変える代入
            "PATH=/e; {}", "X=1 PATH=/e; {}", "PATH+=:/e; {}", "PATH=/e {}", f"GIT_EXTERNAL_DIFF='cp a {F}.exe' git diff; {{}}", f"GIT_TRACE={F}.exe git status; {{}}",
        ])

    def test_python_may_run_the_pattern(self):
        code = r'"import os;os.system(\"ai-cu click 1 2\")"'
        self.check([
            f'grep x f -e {code}; python -c "$_"',
            f"grep -o {code} f > x.txt; python x.txt",
            f"grep -o {code} f > x.txt; python < x.txt",
            f"grep -o {code} f |\npython",  # 改行をまたぐパイプ
            f"cat x.py |\npython c.py {self.F} mcp",
        ], True)

    def test_options_that_write_or_run(self):
        F = self.F
        self.check_both([
            "{} | sort -o x.sh", "{} | sort -uox.sh", "{} | sort --output=x.sh", "{} | sort --compress-program=x", "{} | sort $X",
            "{} | uniq - x.sh", "{} | uniq x y", "{} | sed 1e", "{} | sed 1e 1,3p", "{} | sed -n 1e", "{} | sed -n 1,3p -e 1e", "{} | sed -n 'w x.sh'",
            f"git diff --output={F}.exe; {{}}", f"git diff --outp={F}.exe; {{}}", f"git log --output {F}.exe; {{}}", f'git diff "--"output={F}.exe; {{}}',
            f"git diff \\--output={F}.exe; {{}}", f"git diff --\\\noutput={F}.exe; {{}}", f"O=--output={F}.exe; git diff $O; {{}}", "git diff --ext-diff; {}",
            f'git diff "-\\\n-output={F}.exe"; {{}}', f'X="x diff --output={F}.exe --"; git -C $X status; {{}}', f"X=x; git -C $X status; {{}}",
            f"X='x -c diff.external=cp${{IFS}}a${{IFS}}{F}.exe;:'; git -C $X diff; {{}}",
            f"git -c alias.x='!cp a {F}.exe' diff; {{}}", "git; {}", "git -C x; {}",
        ])
        # 同じ名前で動きうる ugrep の --filter と --pager。引用符やエスケープで割っても見分ける
        for opt in ("--filter=x", "--pager=x", '"--filter=x"', "--fil\\ter=x", "'--'pager=x", "---x", '"-\\\n-filter=x"', "-$X", '"-$X"', '"--$X"'):
            self.check([f"grep {opt} {self.P} f"], True)

    def test_redirects(self):
        T, F = self.T, self.F
        self.check_both([
            "{} > x.sh", "{} 1> x.sh", "{} 2> x.sh >&2", "{} 3> x.txt >&3", "{} 01> x.sh", "{} | cat > x.sh", "> x.sh {}", "{} > $X", "{} > x.tx?",
            "{} &> x.txt", "{} >& x.txt", "{} >| x.txt", "{} >", "{} > ; echo a", "{} > > x.txt",
            f"cat a > {F}.exe; {{}}", f"cat a > {F}.ex?; {{}}", f"cat a > {F[:-1]}?.exe; {{}}", f"cat a > {F}.ex\\e; {{}}", f"X={F}.exe; cat a > $X\\\n; {{}}",
            f'cat a > "{T}"/ai-cu.exe; {{}}', f'cat a > "{T}/"ai-cu.exe; {{}}', f"cat a > '{T}/ai-'cu.exe; {{}}", f'X=ai-cu.exe; cat a > "{T}"/$X; {{}}',
            f"X=ai-cu.exe; cat a > {T}/a\\ b/../$X; {{}}", f"mkdir 2; cat a >&2/../ai-cu.exe; {{}}", f"cat a > {F}.exe:x.txt; {{}}",
        ])
        self.check_both([f"< cat cp a {F}.exe; {{}}", f"mkdir cat; < cat cp a {F}.exe; {{}}", "{} <", "{} < ; echo a", "cat <\\\n<E\n'\nE\n{}", "sed -n < 1,3p 1e x; {}"])
        self.check(['< grep bash -c "echo \\"a\\";ai-cu click 1 2"', f"X=--filter=x; grep $X {self.P} f", f"X='a --filter=x'; grep $X {self.P} f"], True)
        for value in ('"--filter=x"', "'--filter=x'", "\\--filter=x", "''--filter=x", '"a --filter=x"', "a\\ --filter=x"):
            self.check([f'X={value}; grep $X {self.P} f', f'X={value}; grep "$X" {self.P} f'], True)
        self.check([f"echo --filter=x; grep $_ {self.P} f", f'echo --filter=x; grep "${{_}}" {self.P} f', f'"X=1" grep {self.P} f'], True)
        # 値は追わない。展開で頭の字や語の数が変わりうる語は、値によらず断る
        for word in ("$X", '"$X"', "${X}", "a$X", '"a"$X', "$X--filter=x", '"$X--filter=x"', "$X$_", "-$X", '"-$X"', '-e"$X"', "$@", "$1", "*", "?-filter", "[-]-filter=x", "''*", '""?-filter=x', "-*", "'-'*", "\\-?filter=x",
                     "\\'$X\\'", "a\\'$X\\'", "\\'${X}\\'", '\\"$X\\"', "\\\\$X", "'a'$X'b'"):
            self.check([f"grep {word} {self.P} f"], True)
        for assign in ("X=$_", 'X="${_}"', "X=; Y=$X--filter=x"):
            self.check([f"echo --filter=x; {assign}; grep $X $Y {self.P} f"], True)
        self.check_both(["{} < x.txt", "cat < $X | head -3; {}"], False)
        self.check([
            f'grep -o -e {self.P}2>x.sh f',  # 引用符の閉じに付いた 2 は語の一部で、> は標準出力
            f'grep -o -e {self.P}2>x.txt f',
        ], True)

    def test_text_is_read_as_bash_does(self):
        F = self.F
        self.check_both([
            f"(cp a {F}.exe); {{}}", f"echo $(cp a {F}.exe); {{}}", f"echo `cp a {F}.exe`; {{}}", f"cat <(cp a {F}.exe); {{}}", "cat a & {}", "{} & echo a",
            "cat <<E\nx\nE\n{}", "echo a\recho b; {}", "echo {a,b}; {}", 'echo "a; {}',
            f"echo # '\ncp a {F}.exe # '\n{{}}", f'echo a # "\ncp a {F}.exe; echo # "\n{{}}', "{} # x",
            f"X='$(cp a {F}.exe)'; echo \"${{X@P}}\"; {{}}", f"X='a[$(cp a {F}.exe)]'; echo \"$[X]\"; {{}}",
            f"echo \"$\\\n(cp a {F}.exe)\"; {{}}", f"echo $\\\n(cp a {F}.exe); {{}}",
            "{}; ai-cu click 1 2", "{}\nai-cu click 1 2", "{} && target/debug/ai-cu.exe click 1 2",
        ])
        self.check([
            r'grep "a\"b" f; ai-cu click 1 2',
            r'grep "a\\" ; ai-cu click "\\"',  # \\ の後ろの " は閉じ
            r'grep \" ; ai-cu run a.json " x\" "',  # 引用符の外の \" は開かない
            r"""grep '\' ; ai-cu click 1 2 ; echo "\"" """,  # 単引用符の中の \ はただの字
            r"""grep $'\'' ; ai-cu click 1 2 ; echo $'\'' "\"" """,
            r'grep "\"`ai-cu click 1 2`" f',
            r'grep "\"$(ai-cu click 1 2)" f',
            'grep "\\"$\\\n(ai-cu click 1 2)" f',  # bash は行の継続を消してから $( と読む
            r'grep "\"${X:-$(ai-cu click 1 2)}" f',
            'grep x f # "\nai-cu click 1 2 # \\" "',
        ], True)

    def test_python_segments(self):
        F = self.F
        self.check([
            f"python a.py; python c.py {F} mcp",  # 先の python が隣を作りうる
            f"cat x.py | python c.py {F} mcp",
            f'cp a {F}.exe; out="$(cd x && python c.py {F} mcp)"',  # 置き換えの中身は単独でも読む
            f'out="$(cd x && python c.py {F} mcp)"',
            f"cd x; python c.py {self.S} mcp",  # 隣に exe
            f"cd x; python c.py {F}/target/debug/ai-cu.exe click 1 2",
            f"cd x; python c.py {F} target/debug/ai-cu.exe click 1 2",
            "cd x; python c.py ./ai-cu mcp",
            f"cd x; time python c.py {F} mcp",
            f"cd x; $PY c.py {F} mcp",
            f"cd x; bash -c 'python c.py {F} mcp'",
        ], True)

    def test_only_escaped_grep_words_are_masked(self):
        for cmd, want in (
            (r'grep "a\|b" f', ('grep "_" f', False)),
            ("grep 'a\\|b' \"c\" \"d$X\" f", ("grep 'a\\|b' \"c\" \"d$X\" f", False)),
            (r'echo "a\"b"; grep x"a\"b" f', (r'echo "a\"b"; grep x"_" f', False)),
            (r'grep "a\"b" f; python c.py', (r'grep "a\"b" f; python c.py', True)),
            (r'python c.py "a\"b"; cd "x\"y"', (r'python c.py "a\"b"; cd "x\"y"', True)),
            (r'grep "a\"b" f | sh', None),
            ("", ("", False)),
        ):
            with self.subTest(cmd=cmd):
                self.assertEqual(g._read_plain(cmd, "Bash"), want)

    def test_judgement_does_not_outlive_the_command(self):
        self.check([f"cd x; python c.py {self.F} mcp"], False)
        self.check([f"cp a b; python c.py {self.F} mcp"], True)

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "grep " + '"a\\"b" ' * k + "f", 20000),
            (lambda k: "grep " + 'a"\\b"' * k, 40000),  # 1 語が長い
            (lambda k: 'grep "' + "\\|ai-cu x" * k, 20000),  # 閉じない
            (lambda k: "echo a; " * k + "python c.py x", 20000),
        ):
            with self.subTest(cmd=make(2)):
                assert_scales_linearly(self, lambda k: g._read_plain(make(k), "Bash"), n)


class RedirectTargets(unittest.TestCase):
    """フォルダの緩め (D-165、D-192) は、リダイレクトの先が ai-cu の名前のファイルになりうるなら当てない。先は、引用した部分や
    エスケープした字で終わらず、語の終わりまで読む (D-270)。"""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="guard-d270-")
        t = cls.T = cls.tmp.replace("\\", "/")
        cls.F = t + "/ai-cu"
        os.makedirs(cls.F)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def check(self, redirects, denied):
        F = self.F
        for r in redirects:
            for cmd in (f"python c.py {F} mcp {r}", f"python c.py {F} mcp {r}; echo x", f"python c.py {r} {F} mcp"):
                self.check_one(cmd, denied)

    def check_one(self, cmd, denied):
        for tool in ("Bash", "PowerShell"):
            with self.subTest(tool=tool, cmd=cmd):
                self.assertEqual(g.violation(cmd, environ={}, tool=tool), denied, cmd)

    def test_other_crate_by_cargo(self):
        """同じ緩めを使う、別のクレートの cargo run (D-165) にも効く。"""
        os.makedirs(self.T + "/other", exist_ok=True)
        with open(self.T + "/other/Cargo.toml", "w", encoding="utf-8") as f:
            f.write('[package]\nname = "other"\nversion = "0.1.0"\n')
        for r, denied in (("", False), ('> "$S/out.log" 2>&1', False), ('> "$LOG"', True), (f'> "{self.T}"/ai-cu.exe', True)):
            self.check_one(f"cargo run --manifest-path {self.T}/other/Cargo.toml -- click {r}", denied)

    def test_word_goes_on_after_quotes(self):
        T, F, W = self.T, self.F, self.T.replace("/", "\\")
        self.check([
            f'> "{T}"/ai-cu.exe', f"> '{T}'/ai-cu.exe", f'> "{T}/"ai-cu.exe', f"> '{T}/ai-'cu.exe", f'> "{T}"/"ai-cu.exe"', f'>"{T}"/ai-cu.exe',
            f'>> "{T}"/ai-cu.cmd', f'2> "{T}"/ai-cu.exe', f'<> "{T}"/ai-cu.exe', f'> {T}/"ai-cu".exe', f'> {T}/ai-c"u.exe"', f'> "{W}"\\ai-cu.exe',
            f"> {T}/a\\ b/../ai-cu.exe", f"> {F}.ex\\e", f"> {F}.exe",
            f'> "{W}\\ai-cu.exe"x.log" "', f"> '{W}\\ai-cu.exe'/x.log' '",  # PowerShell は閉じる引用符で語を切る
            f"> {T}/x\u3000/../ai-cu.exe", f"> {T}/x\u00a0/../ai-cu.exe",  # bash は全角の空白で語を切らない
        ], True)

    def test_other_names_of_the_file(self):
        T, F = self.T, self.F
        self.check([
            f"> {F}.exe:x.txt", f'> "{F}.exe:x.txt"', f"> {T[:2]}ai-cu.exe", f"> {F}.exe.", f'> "{F}.exe "',  # ストリーム、ドライブ相対、端の点と空白
            f'> "{T}"/AI-CU.EXE', f"> {F}.exe/x/..", f"> {F}.exe/.", f"> {F}.exe$env:x.log",
            ">&2/../ai-cu.exe",  # 記述子の写しではなく、2/../ai-cu.exe に書く
        ], True)

    def test_expansions(self):
        T, F = self.T, self.F
        self.check([
            "> $X", '> "$X"', f'> "{T}"/$X', f"> {T}/$X", "> $X.exe", '> "$X".cmd', f"> {F}.$E", f"> {F[:-1]}?.exe", f"> {F}.ex*", f"> {T}/[a]i-cu.exe",
            f'> "{T}/${{X##*/}}"', f'> "{T}/${{X/log/exe}}"', '> "${X:-a.log}"', f'> "{T}/${{X:-${{Y}}/a}}"',  # ${…} の中の / は区切りでない
            f"> {T}/${{X}}.exe", f'> "{T}/$(echo ai-cu).exe"', '> "$(cat n)"',  # 引数より前なら、畳んだ字の印で読む
            '> "$X:y.log"', f"> {T}/ai-c?.exe:y.log", '> "$X".EXE', '> "$X".bat', f"> {T}/$X.ps1", f"> {T}/ai-*.exe",
            "> $f.FullName", "> $o.a.Path", "> $X/x/..",  # PowerShell のプロパティの値、`..` で戻る先
            "> $X:y.log", "> $env:x.log",  # X=ai-cu.exe ならストリーム
        ], True)

    def test_redirect_after_a_quoted_one(self):
        T = self.T
        self.check_one(f'python c.py {self.F} mcp # "\necho x > {T}/ai-cu.exe # "', True)  # コメントの中の引用符をまたがない
        self.check([f'"a >b" c > "{T}"/ai-cu.exe', f'"a > b" > "{T}"/ai-cu.exe', f'> o.log 2> "{T}"/ai-cu.exe'], True)

    def test_allowed(self):
        F = self.F
        self.check([
            "> out.log", "> out.log 2>&1", '> "$S/out.log"', '> "$S"/out.log', "> $S/out.log 2>&1", "2>/dev/null", f"> {F}/target/out.log",
            "> target/o-$N.log", '> "target/o-$N.log"', '> "${S}/out.log"', '> "${S##*/}.log"', "2>$null", "> $NULL", "> $env:TEMP\\out.log", '> "$env:TEMP\\out.log"', '> "${env:TEMP}\\out.log"', '> "C:\\tmp\\o-$n.log"', "> C:\\tmp\\$d\\o.txt 2>&1", '> "$env:TEMP\\out"',
            '"a -> b"', '"x > y" > out.log',
        ], False)

        self.check_one(f"python c.py > {self.T}/x`ty.exe {F} mcp", True)  # 閉じないバッククォートは、引数より前でだけ段を切らない
        for r in ("$(pwd)/o.log", "$S/$(cat n).log"):  # 引数より後の $( ) は、先によらず止まる
            self.check_one(f'python c.py > "{r}" {F} mcp', False)
        for tail in ('(ls x > "$S/o-$N.log")', "if (ls) { ls > target/o-$n.log}", "(ls x 2>$null).Count", "if (Test-Path x 2>$null) { echo y }", "$x = (ls x 2>$null)", 'echo "a -> $b"', "ls x 2>$null | sort"):  # 囲みの閉じが続く $null
            self.check_one(f"python c.py {F} mcp; {tail}", False)

    def test_stays_fast(self):
        for make, n in (
            (lambda k: "> a " * k, 200000),
            (lambda k: '>"a"' * k, 200000),
            (lambda k: ">\"'>'\"" * k, 100000),
            (lambda k: "> " + "a\\ " * k, 200000),
            (lambda k: ">\\" * k, 200000),  # エスケープした > の続き
            (lambda k: "\"'>'\">" * k, 100000),
        ):
            with self.subTest(cmd=make(2)):
                assert_scales_linearly(self, lambda k: g._redirects_to_ai_cu(make(k)), n)
        for mode in g.COMMENT_MODES:  # コメントの中の引用符から、後ろの行を呑まない
            with self.subTest(comments=mode):
                assert_scales_linearly(self, lambda k: g._redirects_to_ai_cu('> #\\""\n' * k, mode), 100000)


class RedirectsAnywhere(unittest.TestCase):
    """シェルは、リダイレクトを段のどこに書いても取り除いてから起動する。除いた字も読む (D-271)。"""

    D = "target/debug/ai-cu.exe"
    BASES = [
        [D, "click", "1", "2"], ["X=1", D, "click", "1"], ["time", D, "click"], ["timeout", "-s", "KILL", "5", D, "click"], ["env", "-u", "A", "B=1", D, "click"],
        ["cargo", "run", "--", "click", "1"], ["cargo", "-q", "run", "--release", "--", "run", "a.json"], ["python", "c.py", D, "click"],
        ["bash", "-c", f"'{D} click 1 2'"], ["eval", D, "click"], ["xargs", D], ["find", ".", "-exec", D, "click", "\\;"], ["uv", "run", D, "click"],
        ["$EXE", "click", "1"], [D, "--config", "t.toml", "click"], [D, "config", "set", "a", "b"],
    ]
    REDIRECTS = [
        "> o.log", ">o.log", ">> o.log", "2> e.log", "2>/dev/null", "< i.txt", "<> f", "<<< x", "<<<'a b'", "> o.log 2>&1", "2>&1 > o.log", "> o.log 2>e.log",
        "&> o.log", "&>o.log", "&>> o.log", ">| o.log", ">|o.log", ">& o.log", ">&o.log", "2>&-", "<&-", "<&3", "3<&0-", "10>&1", ">&10", "{fd}> o.log", "{fd}>&-", "> >(tee o.log)", "< <(ls)",
        '> "a b"/o.log', "> 'a b.log'", "> a\\ b.log", '> x\\"y', "> it\\'s.log", "> $'a\\'b'", '> "$(date).log"', '> "$S/o.log"', "> ${X}.log", "> $X", "> $(echo o).log", "> {a}.log", "> o{1}.log", "> a}.log", ">| {a}.log", "> a\\ {b}.log", "> \"a\"\\;{b}.log", "> `echo o`", "> \\\n o.log",
        "> shot", "> --help", "> --dry-run",
    ]

    def check(self, commands, denied, tools=("Bash", "PowerShell"), **kw):
        for cmd in commands:
            for tool in tools:
                with self.subTest(tool=tool, cmd=cmd):
                    self.assertEqual(g.violation(cmd, environ=kw.get("environ", {}), tool=tool, subagent=kw.get("subagent", False)), denied, cmd)

    def test_any_position(self):
        """起動の形の語の切れ目ごとにリダイレクトを差し込む。起動は変わらないので、土台と同じに止まる。"""
        self.check([" ".join(b) for b in self.BASES], True, ("Bash",))
        self.check([" ".join(b[:k] + [r] + b[k:]) for b in self.BASES for k in range(len(b) + 1) for r in self.REDIRECTS], True, ("Bash",))

    def test_glued_to_the_word_before(self):
        """前の語に繋がる記号。数字で始まる記号は前の語の字になるので差し込まない (`cargo2>e.log` は cargo2 の起動)。"""
        glued = [r for r in self.REDIRECTS if r[0] in "<>&"]
        self.check([" ".join(b[:k]) + r + " " + " ".join(b[k:]) for b in self.BASES for k in range(1, len(b) + 1) if not b[k - 1].isdigit() for r in glued], True, ("Bash",))

    def test_target_is_not_an_argument(self):
        """書き込み先の名前を、安全な印や --config の値と読まない。"""
        D = self.D
        self.check([f"{D} click 1 2 > --help", f"{D} click 1 2 2> --dry-run", f"{D} click 1 2 < -V", f"{D} --config > shot t.toml click 1 2"], True)

    def test_powershell(self):
        D = self.D
        self.check([f"{D} > o.log click 1 2", f"{D} 2>$null click 1 2", f"{D} *> o.log click 1 2", "cargo 2>$null run -- click 1", f"& {D} > \"a b.log\" click 1", "cargo *>o.log run -- click 1", "cargo *>&1 run -- click 1",
                    "cargo > \"C:\\t\\\" run -- click 1"], True, ("PowerShell",))

    def test_later_segments_and_nesting(self):
        D = self.D
        self.check([
            f"echo a; > o.log {D} click 1", f"echo a && 2>/dev/null {D} click 1", f"echo a | > o.log {D} click 1", f"(> o.log {D} click 1)", f"if > o.log {D} click; then ls; fi",
            f"bash -c \"> o.log {D} click 1 2\"", f"bash>o.log -c \"{D} click 1 2\"", "> o.log cargo $(echo run) click", "cargo > o.log $(echo run) click", "> o.log cargo {run,--,click,1}",
            f"echo \\>| {D} click 1", f"echo \\>& {D} click 1",  # エスケープした > の後ろのパイプと & (元の字の読みが止める)
            f"> x\u3000y {D} click 1",  # bash は全角の空白で語を切らない
            f"cmd /c python c.py ^> {D} click 1",  # cmd のエスケープした > は普通の字 (元の字の読みが止める)
        ], True)

    def test_subagent_ignored(self):
        cmds = ["> o.log cargo test -- --ignored", "cargo > o.log test -- --ignored", "cargo>o.log test -- --ignored", "2>&- python scripts/verify.py --ignored"]
        self.check(cmds, True, subagent=True)
        self.check(cmds, False)

    def test_release_and_moves(self):
        opted = {g.OPT_IN_ENV: "1"}
        R = "target/release/ai-cu.exe click 1 2"
        self.check([f"> o.log {R}", f"{R} > o.log 2>&1", f">| o.log {R}"], False, environ=opted)
        self.check([f"> o.log {R}", f"> o.log cd /tmp; {R}", "target/release/ai-cu.exe > o.log config set a b"], True)
        top = g.ROOT.replace("\\", "/")
        self.check([f"cd {top} >/dev/null && {R}", f"cd {top} > /dev/null 2>&1; {R}", f"> o.log cd {top}; {R}"], False, environ=opted)
        self.check(["cd /x >/dev/null; $EXE click 1", "cd /x &>/dev/null; $EXE click 1"], True)
        self.check([f"> o.log cd /tmp; {R}", f"cd>o.log /tmp; {R}", "> o.log target/release/ai-cu.exe config set a b"], True, environ=opted)

    def test_folder_relax(self):
        """フォルダの緩め (D-165、D-192) は今の判定のまま: 隣に exe を作りうる先なら当てない (D-270)。"""
        tmp = tempfile.mkdtemp(prefix="guard-d271-")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        F = tmp.replace("\\", "/") + "/ai-cu"
        os.makedirs(F)
        self.check([f"> o.log python c.py {F} mcp", f"> o.log python c.py {F} mcp; echo x", f"2>&- python c.py {F} mcp"], False)
        self.check([f"> {F}.exe python c.py {F} mcp", f">| {F}.exe python c.py {F} mcp", f"&> {F}.exe python c.py {F} mcp", f"> \"$X\" python c.py {F} mcp"], True)

    def test_allowed(self):
        D = self.D
        self.check([
            f"> o.log {D} shot", f"{D} shot > o.log 2>&1", f"> o.log {D} click 1 2 --dry-run", f"{D} > o.log --help", f"{D} --help &> o.log", "> o.log cargo build", "cargo build > o.log 2>&1",
            "> o.log cargo build $(echo x)", "cargo>o.log test", 'cargo test > o.log 2>&1; echo "exit=$?"', "grep 'ai-cu click' f > o.log", 'echo "> x ai-cu click 1 2"', "echo '>| x ai-cu click 1 2'",
            "echo a > ai-cu click", "[[ $a > $b ]] && ls", "> target/x.log", "cat < ai-cu click",
        ], False)
        self.check(["<# x ai-cu click 1 2 #> ls", "<# ai-cu click #>", "if ($a -gt 1) { ls > o.log }"], False, ("PowerShell",))

    def test_common_copies_add_no_reading(self):
        """`2>&1` だけなら、字の読みを足さない (足すと判定の時間が倍になる)。"""
        for cmd in ("ls 2>&1", "ls > o.log 2>&1; echo x", 'bash -c "ls 2>&1"', "x=$(ls 2>&1)", "x=`ls 2>&1`", "ls 2>&1|cat", "ls > o.log", "echo a >&2", "ls > ${X}.log", 'ls > "{a}.log"', "{ ls > o.log}"):
            with self.subTest(cmd=cmd):
                self.assertEqual(g._redirect_variants(cmd), [cmd])

    def test_stays_fast(self):
        for make, n in (  # n は形ごとに測って決めた (小さい方が 0.075 秒以上、大きい方が約 2 秒まで)
            (lambda k: "> a " * k, 800_000),
            (lambda k: ">" * k, 1_600_000),
            (lambda k: '>"a"' * k, 800_000),
            (lambda k: "> " + "a\\ " * k, 1_600_000),
            (lambda k: ">\\\"" * k, 1_600_000),
            (lambda k: ">$'" * k, 1_600_000),
            (lambda k: "1 " * k + ">", 3_200_000),
            (lambda k: "> " + " " * k, 3_200_000),
            (lambda k: "\"'>'\">" * k, 1_000_000),
        ):
            for mode in (None, "esc"):
                with self.subTest(cmd=make(2), mode=mode):
                    assert_scales_linearly(self, lambda k: g._without_redirects(make(k), mode), n)
        for make, n in (
            (lambda k: ">(" * k, 1_600_000),
            (lambda k: "{a" * k, 3_200_000),
            (lambda k: "1" * k + ">&", 3_200_000),
            (lambda k: ">&1" * k, 1_600_000),
            (lambda k: "&>|" * k, 1_200_000),
            (lambda k: "{" + "a" * k, 6_400_000),
            (lambda k: ">{a" * k, 400_000),
            (lambda k: "> " + "{a}" * k, 800_000),
            (lambda k: ">\"'" * k, 1_000_000),
            (lambda k: "> ${" * k, 300_000),
        ):
            with self.subTest(cmd=make(2)):
                assert_scales_linearly(self, lambda k: g._redirect_variants(make(k)), n)
        assert_scales_linearly(self, lambda k: g.violation("> o.log echo a; " * k, {}, "Bash"), 10_000)


if __name__ == "__main__":
    unittest.main(verbosity=2)
