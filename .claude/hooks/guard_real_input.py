#!/usr/bin/env python3
"""PreToolUse(Bash|PowerShell|Monitor|mcp__ai-cu__.*) guard: ai-cu の実入力サブコマンドを、テスト以外から直接起動させない。

なぜ hook なのか
---------------
ai-cu は本物のマウスとキーボードを動かす。開発中に AI が誤って実機で `ai-cu run ...` を叩くと、
ユーザーが作業中のウィンドウへ文字が入ったりクリックが飛んだりする。CLAUDE.md の文章 (助言) では
反射的な誤爆を止められないので、コマンドを組み立てた瞬間に発火する PreToolUse で deny する。

何を止めるか
------------
- `ai-cu` (または `cargo run ...`) の起動のうち、読み取り専用と分かっているサブコマンド
  (READ_ONLY) 以外。未知のサブコマンドは「実入力かもしれない」として止める (fail-safe)
- `--dry-run` / `--help` / `--version` が最初の `--` より前に付いていれば通す (`--` の後ろは値。D-207)
- 引数なしの起動は通す (端末が無ければ usage を出して終了する設計。CLAUDE.md 参照)。xargs の後ろは除く
  (標準入力の語が引数になる。D-207)
- 上の 2 つは、起動の直後が置き換えやかっこの開きで、サブコマンドが字面で決まっていないときを除く (D-194)
- `config` は下位コマンドが読み取り (show / path / get / validate / list) のときだけ通す。
  設定ファイルを書き換える下位コマンドは、実機の設定を壊しうるので止める
- `--config` の次の語は、読み取りの語と同じ字 (`--config shot click ...`) でも常に設定のパスの値として読む
  (clap と同じ読み。D-164)

通すもの (D-051)
----------------
検証 (fmt、clippy、test、release ビルド、フィクスチャの実機テスト) を通した release ビルド
`target/release/ai-cu.exe` の起動は、実入力のサブコマンドでも通す。開発中の AI が利用者の代わりに
手動確認を行うため。`cargo run` とデバッグビルド (`target/debug/...`) は、検証前のコードを実機に
向けうるので止めたまま。起動先が文字列から分からない形 (`& $exe run ...`、`Start-Process` と別名の start) も
止めたまま。xargs の後ろでサブコマンドが字面に無い形と置き換えのオプション (-I) のある形、コードの文字列の実行器
(node -e、python -c など) の段も、release で読み取りでも止めたまま (D-207)。awk の system・getline・管の段も同じ (D-209)。
uv run などの後ろに同じ種類の始まり (変数の語を除く) が 5 つ以上並ぶ段も同じ (D-214)。実機に触れる一連の確認の前には、利用者の GO を 1 回もらう (CLAUDE.md)。
利用者の実際の設定ファイルが床になり、AI 側から allow を広げる経路は無い (D-010、D-018)。

通すのは、利用者が Claude Code を起動したシェルに環境変数 AI_CU_MANUAL_CHECK (値は空でなければ何でも)
を付けたセッションだけ。この hook は自分のプロセスの環境を見るので、コマンド文字列の中の
`AI_CU_MANUAL_CHECK=1 target/release/ai-cu.exe ...` では通らない。settings.json の env には書かない
(書くと AI が自分で opt-in できてしまう。テストで固定している)。

通すのは、このリポジトリの根の target/release のものだけで、主エージェントからだけ (D-219)。根からの相対のパスか、根の絶対の
パスで書く。別の場所のコピー (`/tmp/x/target/release/ai-cu.exe`)、変数や置き換えで組んだパス (`"$(pwd)"/target/release/…`)、
根でない所への cd があるコマンドの相対のパスは止める。サブエージェント (入力に agent_id がある) では opt-in が無いのと同じに扱い、
実入力のテスト (`cargo test -- --ignored`、`verify.py --ignored`、テストの実行ファイルの --ignored) も止める。

どこまで見るか
--------------
コマンド文字列に現れる直接の起動 (`out=$(ai-cu ...)`、`time ai-cu ...`、`cargo -q run -- ...`、
`bash -c "..."`、サブシェル、ループの本体) と、python のスクリプトの引数に書かれた ai-cu のパス
(`python docs/manual-check/mcp_client.py target/release/ai-cu.exe mcp -- ...`。D-055 の手順 19) を見る。
python の引数のうち、ai-cu という名前のフォルダ (リポジトリの根など) の絶対パスは、繋ぎの無い 1 段のコマンドか、
先頭の段で後ろの繋ぎが ; && || 改行 (単独の & を含まない。python の前は環境変数の代入だけ) のとき、
実在するフォルダで、隣に起動できるファイル (`<パス>.exe` など) が無いときだけ起動と見ない (フォルダは起動できない。
前の段があるコマンド、パイプや & の繋ぎ、相対のパス、シェルの中の段では今までどおり止める。D-165、D-192)。
リダイレクトの先がその隣のファイルになりうるとき (展開で名前が決まらない `> "$X"` も) も止める (D-270)。
Bash と Monitor で、コマンドの全体が読むだけと字面で決まるとき (許可表の道具と引数だけ。_read_plain) は、前の段やパイプが
あっても python のフォルダの引数を起動と見ず、python の段が無ければ、grep の引数の、エスケープを含む二重引用符の語も
読みから外す (D-269)。
段は `2>&1` などの記述子の写しを取り除いてから分ける (D-192)。
引用符の開閉を字面から決められない形 (閉じていない引用符、エスケープした引用符 \\" \\' `" `'、bash の $'…') は、
推測せず引用符を無視して全部の区切りで分ける分け方と近似の走査で読み、その 2 つには 1 段と先頭の段の緩めを当てない
(D-193。下のコメントの読みは、その読みの厳密な走査で決める。D-202。シェルごとの引用符の読みで足した分け方には
当てない。D-222、D-224)。PowerShell が引用符として読む
Unicode の引用符 (‘ ’ “ ” など) も同じ。行の継続は道具ごとに読む: PowerShell はバッククォート + 改行 (引用符の外)、
Bash と Monitor は \\ + 改行 (引用符の外と二重引用符の中)。どちらも直前のエスケープの字が奇数のときだけ。
シェルの中 (bash -c、powershell -Command) は、そのシェルの規則で読み直す (D-193)。
ai-cu の起動 (直接、cargo run、python の引数のパス) の段の直後が、引数を外から足しうる開き (バッククォート、$(、(、{) のときは、
段の確かな部分 (最初の引用符の字より前。引用符が無ければ、開きに繋がった最後の語より前) を読み直し、サブコマンド
(config なら下位コマンドも) が決まっていなければ止める。cargo のサブコマンドが字面に無いときも同じ。二重引用符の
シェルの中身は、最後の段に起動があって後ろが開きなら、サブコマンドが字面にあっても止める (D-194)。
段を語に分ける読みは最大 7 つ (今までの shlex の読み、語の途中の引用符も範囲と読む読み、エスケープの字が次の 1 字を
語に入れる読み (D-197)、bash の $'…' の中の \\ も読み飛ばす読み、語の途中の引用符を外した語の読み、エスケープの字も
外した語の読み、バッククォートだけを外した語の読み (PowerShell の `target\\debug\\ai`-cu.exe`。D-201)) で、どれかで
起動が見つかれば止める (`X="a b" ai-cu ...`、`--config a\\ shot click ...`、`X=$'a\\' b' ai-cu ...`、
`target/debug/"ai-cu.exe" run ...`、`ai\\-cu run ...`)。外して初めて release のパスになる語 (`target/release/"ai-cu.exe"`) は、
release のパスと読まない (検証済みのパスと言えない)。包みの本文とリダイレクトの先も、引用符とエスケープを外した字でも見る。
引用符の開閉を決められない形では $'…' の中の \\ を読み飛ばす段の走査も足し、PowerShell のバッククォートの
エスケープ (ai`-cu) があれば、下の D-200 の分け方も足す (D-201)。
閉じた置き換え ($( )、${ }、bash のバッククォートの対) は、目印 1 字に畳んだ文字列と、置き換えの中身も同じに読み、どれかで
起動が見つかれば止める (`X="$(pwd)/t" ai-cu ...`、`bash -c "cd $(pwd) && ai-cu ..."`。D-198)。
エスケープした区切りの字 (\\; \\| `; など) があれば、そこで切らない分け方も足して読み、どれかで起動が見つかれば止める
(`X=a\\;b ai-cu run ...`。足した分け方の 1 段と先頭の段の緩めは、その分け方の段と繋ぎで決め直す。引用符の開閉を
決められない形では当てない (コメントを重ねた分け方は、コメントの読みの厳密な走査で決める。D-202)。D-200)。
引用符の外のコメント (# から行末。bash の語の頭の # だけを読む分け方と、直前の字を問わない分け方の 2 つ。PowerShell の
<# … #>) があれば、コメントを読み飛ばす分け方も足して読み、
エスケープした区切りの分け方と重ねた分け方も足す (`echo a # it's<改行>ai-cu run … # it's` のコメントの中の引用符で
対がずれる形。行の継続の判定も同じコメントの判定を使う)。緩めは分け方ごとに、その分け方の段と繋ぎで決める (D-202)。
引用符の開閉を決められない形でも読めるように、シェルごとの引用符の読み (PowerShell はバッククォートだけ、bash は \\ だけがエスケープ) に
コメントの読みを重ねた分け方も足す (`echo don’t; ai-cu run … # --dry-run` のコメントの中だけの印。緩めは当てない。D-222)。
エスケープした区切りで切らない読みにも、コメントの有無によらず、同じシェルごとの読みを重ねる
(`echo $'it\\'s'; X=a\\;b ai-cu run …`。緩めは当てない。D-224)。
PowerShell は単独の CR (CR LF の CR を除く) を改行と同じに読む (文の切れ目、行のコメントの終わり、バッククォートの後ろの
継続) ので、単独の CR があれば、改行に替えた字も読み、どれかで起動が見つかれば止める。道具を問わない (D-203)。
起動先が字面で分からない段の頭 (変数 `$PY`・`${PY}`、置き換えだけの語 `"$(which python)"`) は python でありうるので、後ろの語を
python の引数と同じに読む (フォルダの緩めも python と同じ)。中身が ai-cu を名指す置き換え (`"$(which ai-cu)"`) が頭なら
ai-cu の起動と読む。cargo のサブコマンドの位置の変数はサブコマンドが決まっていないと読み、`--bin` / `-p` の値の変数は
ai-cu かもしれないと読む。bash のヒアドキュメントがあれば、本文と終わりの行を空の行にした字も読む (本文の対にならない
引用符で走査が閉じを見失わないように。道具を問わない)。終わりの語を引用しないものは、本文の行から引用符を除いた字も
読む (本文の置き換えは走る) (D-204)。
出力が字面で決まらない置き換え (`$(cat exe.txt)`、`$(which $X)`) は、起動先の位置で変数と同じに読む。名前を引くだけの
置き換え (`$(which cargo)`、`$(command -v bash)`) は、引いた名前に畳んだ字も読む。timeout の時間と launcher の値
(env -u、sudo -u など) の後ろの語も起動先の位置と読む (env -i などの値を取らないオプションは値と読まない)。
ヒアドキュメントの終わりの語は bash と同じく引用符とエスケープを外して読み (`<<'E O'`、`<<E"OF"`)、本文の行を空にして
終わりの行を残した字も読む。置き換えの中のヒアドキュメントは本文の行を空にした中身を読む。PowerShell のヒアストリング
(@' … '@、@" … "@) があれば、本文の行を空にした字も読む。道具を問わない (D-206)。
引数をコマンドとして読み直す頭と前置きも読む: eval はシェルと同じに中身を読み、`.`・source・パスで書いた launcher
(/usr/bin/env) は launcher と読み、シェルの中身は値を取るオプションの後ろの中身の旗 (`bash -o pipefail -c`) からも読む。
PowerShell の start は Start-Process と同じに本文の ai-cu を見る。xargs の後ろは、標準入力の語でサブコマンドが決まる
起動と、置き換えのオプションのある段の起動を止める。find の -exec の後ろ、env の -S の値、uv run・npx・wt などの後ろ、
PowerShell の -EncodedCommand を戻した字はコマンドとして読み直し、コードの文字列の実行器 (node -e、python -c など) は
本文の ai-cu の名前で止める。`{}` を中立の語に替えた字も足して読む。安全な印は最初の `--` より前だけ数える (D-207)。
launcher の名前のオプション (env -u、env -C、sudo -u など) の値が引用しない変数を含む語 (`env -u A$B <exe> …`) なら、値を
起動先と読む読みに加えて、値ごと読み飛ばす読みも足す。段の頭・xargs の起動先・cargo のサブコマンドの位置・python の引数の
語の basename の途中に変数がある語 (`A$B`、`x${Y}`、`cargo ru$N`) は、語の全体が変数の語と同じに読む (D-208)。
コードの文字列の実行器は、表に無いオプションの直後の、スクリプトのパスに見えない語 1 つを値と読んで後ろの -e を読み続ける
(`node --foo x -e …`)。python の名前の族 (python3.13、pythonw、pyw) は python・py と同じに読み、Rscript の -e と、awk の
system・getline・管の段も本文の ai-cu の名前で止める。uvx・pipx run の後ろも読む。PowerShell の -Command は `--` と長いダッシュの綴り (`pwsh --command`、`pwsh –c`) の後ろも
中身として読む。足した頭と綴りは今の読みの始まりを動かさない (D-209)。
uv run・npx などの後ろは、変数の語・読む頭・launcher・D-209 で足した頭のそれぞれについて、前から 2 個と後ろから 2 個の語から
コマンドとして読み直す (道具のオプションの値の語 (`uv run --with node cargo run …`) が後ろの本物を隠さないように)。変数の語を
除く種類が 5 つ以上並んで間に読まない始まりが残れば、本文に ai-cu か cargo の名前があるときに止める (D-214)。
知っている名前 (cargo、ai-cu、上の頭の名前) に .com・.bat・.cmd・.ps1 が付いた語 (`npx.cmd`、`cargo.bat`) があれば、拡張子を
外した字も足して読む。`target/release/ai-cu.cmd` は release のパスと読まない。名前と拡張子の間に引用符が挟まる語
(`npx".cmd"`) は読まない (D-215)。
uv run・npx などの引数の 1 語がコマンドの行のとき (`npx -c 'cargo run …'`、`yarn exec '…'`) は、語に ai-cu か cargo の名前があれば
コマンドとして読み直す。オプションに繋いだ値 (`npx --call='…'`、`npx -c='…'`、`-x'…'`) も読む (D-216)。
シェルの中身、env の -S の値、道具に渡す 1 語は、両端の引用符を続けて外した字に加えて、対の引用符を 1 組だけ外した字と、複数の
語なら引用符を残して繋いだ字も読む (`bash -c "npx --call='cargo run …'"`、`npx -c '"C:/x y/cargo.exe" run …'`、
`cmd /c npx --call='cargo run …'`)。道具の下位コマンドより前の 1 語 (`npm --call='…' exec`)、名前に `.` や `:` を含む
オプションの値 (`--a.b='…'`)、`:` で繋いだ値 (`-Command:'…'`) も読む (D-217)。
PowerShell のメンバーの参照 (`$x.Exe`、`$x['exe']`) を字面で決まらない語から外すのは、式の位置 (段の頭で、前に launcher も `&` も
無い。`Where-Object { $_.Name -eq 'move' }`) だけにする。`&`・`.`・launcher の後ろと引数の位置 (`& $x.Exe click`、
`python c.py $x.Exe click`、`find . -exec $x.Exe click`、`pwsh -c $x.Exe click`) では、語の全体が変数の語と同じに読む (D-218)。
知っている名前の端の空白と点 (`"target/debug/ai-cu.exe " click`、`cargo.exe. run`) を落とした字と、PowerShell が空白と読む字
(全角空白、NBSP など) を半角の空白に替えた字も足して読む。Windows は名前の端の空白と点を落として起動することがある (D-220)。
PowerShell が引用符と読む Unicode の字 (‘ ’ “ ” など) を ASCII の引用符に替えた字も足して読む (`& “target/debug/ai-cu.exe” click`。D-221)。
起動先が式で決まる PowerShell の呼び出し (`& (Join-Path target ai-cu.exe) run`) は、中身を読まずに止める。Bash の道具の
`ls & (cd <ai-cu で終わるパス>; …)` は裏で走らせる & とサブシェルなので、PowerShell の名前があるか、& が文字列の頭か区切りの直後にあるときだけ止める (D-223)。
python の引数の変数の後ろに実入力のサブコマンドと同じ字があれば、変数は ai-cu のパスかもしれないので止める。ただし Bash の道具で、
その変数の値が 1 語の .py のパスだとコマンドの字面で決まるとき (`S=t/c.py; python $S restore`) は、パスを字面で書いたときと同じに通す (D-241)。
シェルは、リダイレクトを段のどこに書いても取り除いてから起動するので、記号と先の語を除いた字も足して読む
(`> o.log ai-cu run …`、`cargo>o.log run …`、`ai-cu run a.json > --help`)。段の走査が切る記号 (`&>`、`>|`、`2>&-` など) は、そろえた字も読む (D-271)。
1 段のコマンドで絶対のパスのとき (先頭の段への広げは python と、起動先が字面で分からない頭だけ。D-192、D-204)、`cargo run --manifest-path <M>` の M が ai-cu でない別のクレート (名前・[[bin]]・
src/bin/ の項目のどれも ai-cu らしくなく、workspace でない) を指し、`-p` / `--bin` が無ければ、ai-cu の起動と見ない (D-165)。
release の場所は字面で比べる (入力の cwd と組み、区切り・`..`・大文字小文字・Git Bash の `/x/…` をそろえる)。cd の類は段の頭の語と
して見つけたものだけを移動と数え、行き先が字面で根なら数えない。移動の順番は見ない (起動の後ろの cd、サブシェルに閉じた cd も数える)。
env -C や find -execdir の移動、`uv run scripts/verify.py --ignored`、Start-Process に渡した cargo は見ない (D-219)。
スクリプトの中身や、名前を変えてコピーした実行ファイルの起動は文字列に現れないので見えない。MCP のクライアント
(Claude Code の設定) からの起動も見えない (debug ビルドの `ai-cu mcp` は実入力の道具をバイナリ側で断る。D-055)。
MCP の道具 (mcp__ai-cu__*) の呼び出しは、サブエージェントのものだけを見て、読み取りの道具と dry_run: true のほかを止める (D-267)。偶発の誤爆を止めるためのシートベルトであって、意図的な回避を止める
境界ではない。バイナリ側の実行時ガード (環境変数 AI_CU_DEV_FORBID_REAL_INPUT。D-022) は残っているが、
このリポジトリの settings.json では設定しない (D-051)。

実入力の検証は `cargo test` (モック) と、フィクスチャウィンドウ限定の `cargo test -- --ignored` で行い、
その後に release ビルドで手動確認の手順 (docs/manual-check/CHECKLIST.md) を行う。
この規則を緩めるときは docs/decisions.md に判断を追記すること。

設計の約束 (ユーザーのグローバル hook と同じ)
-------------------------------------------
1. 何があっても exit 0。deny は JSON (permissionDecision) でだけ出す。判定の途中で例外が出たら、コマンドに ai-cu か cargo の
   字があるときだけ deny し、ほかは通す (D-267)
2. 当たっていない command では黙る
3. stdout は bytes で書き、reason は ASCII のみ (この PC のコンソールは CP932)
"""

import base64
import json
import ntpath
import os
import posixpath
import re
import shlex
import sys

# 実入力を行わないと分かっているサブコマンド。実キャプチャを行うのは `shot`、`pixel`、`--shot` を付けた `wait-for`
# で、撮影の許可と守りは本体が受け持つ (D-162)。足すときは docs/decisions.md に理由を書く。
# `shot` は画面を撮る (入力は送らない)。出力先の制限は無いので、撮った画像は個人情報を含みうる前提で扱う。
# `guide` は埋め込んだ手引きの文字列を出すだけ (D-048)
# `find` と `text` は UI Automation で要素の名前、矩形、文字列を読むだけで、入力は送らない。要素の名前と文字列は
# 画面上の情報だが、`windows` の題名と同じ扱い。開発シェルでは最下層 (D-022) が拒否する (D-054 の追記)
# `wait-for` は find / text と同じ読み取り (ウィンドウ、要素、文字列が出る / 消えるまで繰り返し読む) で、入力は送らない (D-068 の追記)
# `tree` は find と同じ UI Automation の読み取り (要素の木を深さで切って返す) で、入力は送らない (D-084)
# `pixel` は画面座標の点の色を読むだけで、入力は送らない。撮影と同じ許可と守りを点ごとの 1x1 に掛ける (D-146、D-162)
READ_ONLY = {
    "shot", "validate", "schema", "info", "help", "version",
    "check", "doctor", "list", "windows", "explain", "completions", "guide",
    "find", "text", "wait-for", "tree", "pixel",
}
# `config` は下位コマンドで判定する。設定を書き換えるもの (set / init / edit / reset など) は通さない
CONFIG_READ = {"show", "path", "get", "validate", "list"}
# 実入力を行う既知のサブコマンド名。オプションの値とサブコマンドを見分けるためだけに使う。
# `mcp` は常駐の MCP サーバーで、道具として実入力を送る (D-055)。`focus` は前面化 (D-050)
# `resize` は許可された窓の大きさを変える (入力は送らないが、実デスクトップの窓を変える。D-150)
# `clipboard` は利用者のクリップボードに文字を置く (入力は送らないが、元の中身は戻らない。D-157)
ACTIONS = {"run", "click", "dblclick", "double-click", "drag", "move", "type", "key", "scroll", "wait", "focus", "mcp", "close", "resize", "clipboard", "minimize", "restore"}
SAFE_FLAGS = {"--help", "-h", "--version", "-V", "--dry-run"}
# サブコマンドの前に置ける値つきオプション (今は src/cli.rs の global な `--config` だけ) の写し。
# clap と同じく、次の語は中身によらず (読み取りの語でも、空でも) 値として 1 語消費する (D-164)。
# 手で揃える: src/cli.rs のテスト step_window_hint_targets_match_clap_definition (global な値つきオプションを
# config だけに固定) が落ちたら、ここにも足す。そのテストが数えないもの (global でない最上位の値つきオプション、
# `--config` の短い名前や別名) を足すときも、ここに足す
VALUE_OPTS = {"--config"}

# 次のコマンドをそのまま実行するだけの語。読み飛ばして、実際に始まる語を見る
LAUNCHERS = {
    "env", "time", "timeout", "nohup", "xargs", "exec", "command", "builtin", "call", "sudo", "nice",
    "stdbuf", "setsid", "start", "then", "do", "else", "elif", "if", "while", "until", "!",
    ".", "source",  # PowerShell の `. <exe>` は exe を走らせ、bash の `. <file>` / `source <file>` は file を読む (D-207)
}
# launcher の値付きオプション (timeout -s KILL 5 ai-cu ...、xargs -a FILE ai-cu ... など)
LAUNCHER_VALUE_OPTS = {"-s", "-k", "-a", "-i", "-I", "-n", "-P", "-d", "-t", "--signal", "--kill-after"}
# 値を取る launcher のオプションのうち、値が引用しない変数なら値と読まないもの (env -u NAME、env -C DIR。sudo の -u USER と
# -C NUM も値を取る)。引用しない変数は空にも複数の語にもなり、後ろの語が値になりうる (env -C $DIR cp <exe> は DIR が空なら
# <exe> を起動する) ので、その変数を起動先と読む今までの読みを残す (_launcher_step。D-206)。値が語の一部にだけ変数を含む
# (`env -u A$B <exe>`) と値の語は頭の分岐に当たらないので、値ごと読み飛ばす読みも足す (_reading_heads。D-208)
LAUNCHER_NAME_OPTS = {"-u", "-C", "--unset", "--chdir"}
# LAUNCHER_VALUE_OPTS のうち、その launcher では値を取らないもの (env -i、xargs -i と -t、sudo -s -k -i -n -P)。値と読むと
# 後ろの起動先を読み飛ばす (_launcher_step。D-206)。逆に値を取るものをここに入れると、値を起動先と読み、その後ろの本当の
# 起動先を読まなくなる (緩む) ので、値を取らないと確かなものだけを入れる
LAUNCHER_FLAG_OPTS = {"env": {"-i"}, "xargs": {"-i", "-t"}, "sudo": {"-s", "-k", "-i", "-n", "-P"}}
# その launcher でだけ値を取るオプション (xargs -E x、-L 1、--max-args 1 など。D-207)。全部の launcher に足すと、値を
# 取らない同じ字 (sudo -E) の後ろの起動先を値と読んで緩むので、launcher ごとに持つ。値が `=` で繋がるだけの長い形
# (--eof、--replace、--max-lines) と、値を繋いだときだけ取る短い形 (xargs -e、-l、-i) は入れない
LAUNCHER_ONLY_VALUE_OPTS = {
    "xargs": {"-E", "-L", "-J", "--max-args", "--max-procs", "--max-chars", "--delimiter", "--arg-file", "--process-slot-var"},
}
# xargs の、標準入力の語で引数の中の字を置き換えるオプション: -I R、-iR (と -i)、BSD の -J R、--replace[=R]。短いオプションの
# 塊の中の字 (-0I) も (D-207)
XARGS_REPLACE = re.compile(r"^(?:-[^-]*[IiJ]|--r(?:e(?:p(?:l(?:a(?:c(?:e)?)?)?)?)?)?(?:=|$))")  # 長い形の省略 (--repl) も
# 引数がコマンドラインそのものになるシェル: 中身を再帰して見る。値は中身を読む道具 (行の継続の読み。D-193)
SHELLS = {
    "cmd": None, "powershell": "PowerShell", "pwsh": "PowerShell", "invoke-expression": "PowerShell", "iex": "PowerShell",
    "bash": "Bash", "sh": "Bash", "zsh": "Bash", "wsl": "Bash",
    "eval": "Bash",  # 引数を空白で繋いでコマンドとして読み直す (D-207)
}
# 引数を解釈できない包み。本文のどこかに ai-cu があれば止める
TEXT_WRAPPERS = {"start-process", "saps"}
# 段の前置き (launcher) のうち、引数を解釈できない包みでもあるもの。PowerShell の start は Start-Process の別名で、
# -ArgumentList の値が起動先の引数になる。前置きに読み飛ばした語にあれば、段の本文のどこかに ai-cu があれば止める (D-207)
TEXT_LAUNCHERS = {"start"}
# 引数を標準入力から足す launcher。起動のサブコマンドが字面で決まっていなければ止める (`echo click | xargs ai-cu`。D-207)
STDIN_LAUNCHERS = {"xargs"}
# 後ろに足された語を中身の位置引数 ($0 以降) にするシェル (bash -c '…' _)。xargs の判定では見ない: 中身が参照する "$@"
# や $1 は字面で決まらないサブコマンドとして今の読みで止まる。cmd /c・pwsh -Command・wsl は足された語をコマンドラインに
# 繋ぐので入れない (D-207)
POSITIONAL_SHELLS = {"bash", "sh", "zsh"}
# 後ろの語をコマンドとして走らせる find のオプション (; か {} + まで。D-207)
FIND_EXEC = {"-exec", "-execdir", "-ok", "-okdir"}
# _brace_variants の、find の -exec がありうる字の印と、単独の `{` / `}` の語 (D-207)
FIND_EXEC_WORD = re.compile(r"-(?:exec|ok)", re.I)
LONE_BRACE = re.compile(r"(?<!\S)[{}](?!\S)")
# 後ろのどこかの語からコマンドを走らせる道具と、その下位コマンド (None は下位コマンドなし)。オプションの値と起動先を
# 字面で分けられないので、後ろの読む頭の語 (_reads_command、_late_head) か変数の語から読み、ai-cu のパスはどこにあっても
# 起動と読む (D-207、D-209)
RUN_WRAPPERS = {
    "uv": ("run",), "poetry": ("run",), "pipenv": ("run",), "pdm": ("run",), "hatch": ("run",), "conda": ("run",),
    "pixi": ("run",), "npm": ("exec", "x"), "pnpm": ("exec", "dlx"), "yarn": ("exec", "dlx"),
    "npx": None, "pnpx": None, "bunx": None, "wt": None, "uvx": None, "pipx": ("run",),
}
# 引数のコードの文字列を走らせる実行器と、そのオプション (長い形か下位コマンドの語, 短い形の字, 次の語を値に取る
# オプション)。本文のどこかに ai-cu があれば止める (_code_option。D-207)。値の表は実行器ごと: 同じ字でも意味が違う
# (ruby の -r は値を取り、php の -r はコード。perl・ruby の -W は値を取らない)。表に無いオプションの直後の、スクリプトの
# パスに見えない素の語 1 つは値と読んで読み続ける (_code_option。D-209)。表に足すオプションが実際には値を取らなくても
# 緩まない (値の位置の `-` で始まる語は値と読まない)。python の名前の族は _runner_key で畳んで引く (表に版つきの名前を
# 足さない。`python3` は _is_known_head の写しのために SCRIPT_RUNNERS にだけ残す)
_NODE_VALUES = {
    "-r", "--require", "--import", "--loader", "-C", "--conditions", "--title", "--input-type", "--env-file",
    "--env-file-if-exists", "--experimental-loader", "--inspect-port", "--redirect-warnings", "--disable-warning",
    "--watch-path",
}
_RUBY_VALUES = {"-I", "-r", "-C", "--encoding", "--external-encoding", "--internal-encoding", "--enable", "--disable"}
_PYTHON_VALUES = {"-W", "-X", "--check-hash-based-pycs"}
CODE_RUNNERS = {
    "node": ({"--eval", "--print"}, "ep", _NODE_VALUES), "bun": ({"--eval", "--print"}, "ep", _NODE_VALUES),
    "deno": ({"eval", "--eval"}, "", set()),
    "perl": (set(), "eE", set()), "ruby": (set(), "e", _RUBY_VALUES),
    "php": ({"--run", "--process-begin", "--process-code", "--process-end"}, "rBRE", {"-d", "-c", "-z"}),
    "python": (set(), "c", _PYTHON_VALUES), "py": (set(), "c", _PYTHON_VALUES), "rscript": (set(), "e", set()),
}
# 実行器の下位コマンドで、後ろのオプションを読み続ける語 (`deno repl --eval "…"`。D-209)
CODE_SUBCOMMANDS = {"deno": {"repl"}}
# 次の語をモジュールとして取るオプションの字 (python の -m)。_code_stop と _code_option の塊の読みがここ 1 か所を引く (D-209)
MODULE_OPT = {"python": "m", "py": "m"}
# D-209 で足した短い形の値のオプションの字。値が次の語のとき (字が塊の最後のとき) だけ値つきと読む。塊の途中なら残りの字も
# 読む (`perl -I/usr/share/perl5 x.pl …` の `e` を、D-209 の前と同じにコードの字と読んで止める)
SPLIT_VALUES = {"perl": {"I", "M", "m"}, "ruby": {"E"}, "php": {"F"}}
# 版つきなどの python の名前 (python3、python3.13、pythonw、python3.13t)。_runner_key が python に畳む (D-209)
_PYTHON_NAME = r"pythonw?(?:\d+(?:\.\d+)*)?t?w?"  # EXT_NAME と _EDGE_NAME も同じ字から組む (D-215、D-220)
PYTHON_NAME = re.compile("^" + _PYTHON_NAME + "$")
# awk の族と、そのプログラムがコマンドを走らせる印 (system、getline、コマンドへの管)。プログラムは位置の引数で
# オプションで見分けられないので、語ごとに印があるときだけ本文の ai-cu の名前で止める (_awk_runs。D-209)
AWK_RUNNERS = frozenset({"awk", "gawk", "mawk", "nawk"})
AWK_EXEC = re.compile(r"\bsystem\b|\bgetline\b")
# 管を探す前に除く文字列と正規表現。正規表現の `/` は字の頭か演算子の後ろだけ (割り算の `/` は値の後ろに来る。
# `x=4/2;print|c;y=1/2` の管を消さない)。先頭の `\\.` は、閉じない引用の後ろの `\"` ごとに末尾まで読み直さないため (二乗)
AWK_STRING_OR_REGEX = re.compile(r'\\.|"(?:\\.|[^"\\])*"|(?:^|[({,;!~&|=])\s*/(?:\\.|[^/\\\n])*/', re.S)
AWK_PIPE = re.compile(r'(?<!\|)\|&?\s*["\w(]')
# 道具の後ろの読み直しの始まり (_run_wrapper_invocations。種類ごと) と PWSH_CMD_OPT の旗を、前からと後ろからこの数ずつ読む
# (_end_starts。D-209、D-214)。1 つだけだと値の位置の語が後ろの本物を隠し、全部だとほぼ二乗になる
LATE_STARTS = 2
# 読まない始まりが残る段で、ai-cu の名前と並べて見るコマンドとしての cargo (_text_may_launch。D-214)。パスの `/cargo` と
# `cargo.exe` は数え、`Cargo.toml`・`cargo-deny`・`my-cargo` は数えない。道具に 1 語で渡すコマンドの行を読み直す条件にも
# 使う (_one_word_commands。D-216)
CARGO_IN_TEXT = re.compile(r"(?<![\w.-])cargo(?:\.exe)?(?![\w.-])", re.I)
# 道具のオプションに繋いだ値 (_one_word_commands。D-216)。npm は `=` で割り、先頭の `-` を何個でも外すので、`--call=…`・
# `-c=…`・`-call=…` を受ける。`-x…` は、値を短いオプションに直に繋ぐ道具のため。名前は `.` や `:` を含んでもよい
# (`--a.b=…`)。`:` で繋ぐ形 (`-Command:…`) の名前から `=` を除くのは、`--title=fix: …` の文の途中を値と読まないため (D-217)
ATTACHED_VALUES = (
    re.compile(r"^--?[^\s=]+=(.+)$", re.S),
    re.compile(r"^--?[^\s:=]+:(.+)$", re.S),
    re.compile(r"^-[A-Za-z](.+)$", re.S),
)
# D-209 で足した頭。_reads_command では偽にし (読む頭の始まりの数を値の位置の語で使わない)、_late_head の別の始まりから読む
LATE_HEADS = frozenset({"rscript", "uvx", "pipx"}) | AWK_RUNNERS
# PowerShell の -EncodedCommand (省略の -e・-ec・-enc なども)。値は UTF-16LE の base64 (D-207)
# オプションの前置きは `-`・`--`・`/` と長いダッシュ (PWSH_DASH。PWSH_CMD_OPT と共通。D-209)
PWSH_DASH = r"(?:--?|/|[\u2013\u2014\u2015])"
ENCODED_OPT = re.compile(r"^" + PWSH_DASH + r"(?:e|ec|en(?:c(?:o(?:d(?:e(?:d(?:c(?:o(?:m(?:m(?:a(?:n(?:d)?)?)?)?)?)?)?)?)?)?)?)?)$", re.I)
# env -S の値の中で語の区切りになるエスケープ (\_ は空白、\t \n \v \f \r も) と、後ろを捨てる \c (D-207)
ENV_SPLIT_SEP = re.compile(r"\\[_tnvfr]")
# env の、値の文字列を語に分けてコマンドの頭に置くオプション (env -S '<コマンド>'。D-207)。短い形は、値を取らない
# オプション (-i、-0、-v) を前に繋いだ塊 (-iS) も読む。group 1 は S に繋いだ値 (空なら次の語が値)
ENV_SPLIT_SHORT = re.compile(r"^-[i0v]*S(.*)$", re.S)
# シェルの中身の旗: bash の -c (短いオプションの塊の最後の c も。-lc、-ec)、cmd の /c と /k、PowerShell の -Command と
# -CommandWithArgs (と省略)。この後ろが中身 (値を取るオプションが前にあるときの読み。D-207)。Git Bash の `cmd //c`
# (MSYS が /c に直して渡す) も。PowerShell の -Command の省略は PWSH_COMMAND から組む (片方だけ直して食い違わないように)
PWSH_COMMAND = r"c(?:o(?:m(?:m(?:a(?:n(?:d)?)?)?)?)?)?|commandwithargs|cwa"
SHELL_CMD_OPT = re.compile(r"^(?:-[A-Za-z]*c|/{1,2}[ck]|[-/](?:" + PWSH_COMMAND + r"))$", re.I)
# PowerShell の -Command の `--` と長いダッシュの綴りも含む形 (`pwsh --command`、`pwsh –c`)。SHELL_CMD_OPT は広げず、別の
# 始まりとして足す (広げると最初の旗が前の値の語に移って `pwsh -WorkingDirectory --command -Command '…'` が緩む)。
# PWSH_TAIL_OPT も広げない (-EncodedCommand の探しが打ち切られて緩む)。SHELL_LEAD_OPT も広げない (bash の
# `--rcfile f` の値を中身の頭と読み替える) (D-209)
PWSH_CMD_OPT = re.compile(r"^" + PWSH_DASH + r"(?:" + PWSH_COMMAND + r")$", re.I)
# PowerShell の後ろの語を -EncodedCommand として探すのを打ち切るオプション: -Command / -File / -CommandWithArgs
# (とその省略)。この後ろの語はコマンドかスクリプトの引数 (`pwsh -File b.ps1 -e prod`。D-207)
PWSH_TAIL_OPT = re.compile(r"^[-/](?:" + PWSH_COMMAND + r"|f(?:i(?:l(?:e)?)?)?)$", re.I)
# シェルの中身の前で読み飛ばすオプション: -lc、-Command、/c、Git Bash の //c、オプションの終わりの -- と - (D-207)
SHELL_LEAD_OPT = re.compile(r"^(?:-[A-Za-z]+|/{1,2}[A-Za-z]+|--?)$")
# スクリプトの実行器。引数のどこかにある ai-cu のパス (手動確認の客 docs/manual-check/mcp_client.py が
# release のパスを引数に取る形。D-055) を、その起動として見る。パスが変数なら起動先が分からないので止める
# (値が .py のパスだと決まる bash の変数を除く。D-241)。
# python の名前の族は _runner_key で畳んで引く (表に版つきの名前を足さない。`python3` は _is_known_head が引くので残す。D-209)
SCRIPT_RUNNERS = {"python", "python3", "py"}

CARGO_GLOBAL_VALUE = {"--color", "-C", "-Z", "--config"}
CARGO_RUN_VALUE = {
    "--manifest-path", "--features", "-F", "--target", "--profile", "--target-dir", "-j", "--jobs",
    "--config", "--color", "-Z", "--message-format",
}

ENV_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
# 畳んだ置き換えの目印 (D-198)。どちらも 1 字なので、畳んだ文字列は元より必ず短い。パス・数・サブコマンド・引用符の
# どれにも見えない私用領域の字 (見えない字なので番号で書く)。${ } (中に $( ) かバッククォートの無いもの) は $NAME と同じに
# 読むので分ける: 起動先が変数の形 (BARE_VAR) の判定に掛け、引数の切れ目 (_before_mark) には数えない
FOLDED = chr(0xE000)
FOLDED_VAR = chr(0xE001)
# 中身が ai-cu を名指す $( ) とバッククォート ("$(which ai-cu)")。FOLDED と同じく引数の切れ目で、頭の語なら ai-cu の起動と読む (D-204)
FOLDED_AI = chr(0xE003)
# 中身の出力が字面で決まらない $( ) とバッククォート (`$(cat exe.txt)`、`$(which $X)`)。FOLDED と同じく引数の切れ目で、
# 起動先の位置では変数と同じに読む (後ろが実入力のサブコマンドなら止める)。FOLDED は字面の名前を引くだけの置き換え
# (`$(which npm)`。_lookup_name) に残す (D-206)
FOLDED_UNK = chr(0xE004)
MARKS = FOLDED + FOLDED_VAR + FOLDED_AI + FOLDED_UNK
CUTS = FOLDED + FOLDED_AI + FOLDED_UNK  # 引数の切れ目と読む目印 (_before_mark。${ } の FOLDED_VAR は ただの字)
# 字面の名前を引くだけの置き換えの頭 (_lookup_name。D-206)。basename (小文字、.exe を除く) で比べる。値は許す前置きの語
LOOKUPS = {"which": (), "where": (), "get-command": (), "gcm": (), "command": ("-v",), "type": ("-p", "-P")}
LOOKUP_NAME = re.compile(r"^[A-Za-z0-9_.+-]+$")
# 外した語の読み (D-201) で、引用符かエスケープの字を外して字が変わった語 (外す前は release のパスでなかったもの) の
# 末尾に付ける印。_unquote が消すので他の判定には見えず、_is_release_path と _embedded_var (外した語でディレクトリの区切りが
# 消えた語を偽にする。D-208) が見る (外して初めて release のパスになる語は、検証済みのパスと言えない)
BARE = chr(0xE002)
BARE_VAR = re.compile(r"^(?:\$\{?[A-Za-z_][\w:]*\}?|" + FOLDED_VAR + r")$")
# 語の中の変数 (`ai-$X`、`$B-cu`)。cargo の --bin / -p の値で、別のパッケージと読まない印 (D-204)。頭の語の basename の
# 途中の変数 (_embedded_var。D-208)
VAR_IN_WORD = re.compile(r"\$\{?[A-Za-z_]")
# bash の変数に 1 語の .py / .pyw のパスを入れる文 (`S=t/c.py;`。_script_vars。D-241)。group 1 が名前。値の後ろは文の終わりまで見る:
# `S=c.py cmd` はそのコマンドの環境だけを変え、`S=c.py &` と `S=c.py |` はサブシェルで走るので、後ろの $S に残らない
SCRIPT_ASSIGN = re.compile(r"(?<![^\s;&|(){}])([A-Za-z_]\w*)=(['\"]?)[\w.:/\\~-]+\.pyw?\2[ \t]*(?=[\r\n;]|&&|$)")
SHELL_NAME = re.compile(r"[A-Za-z_]\w*")
# 名前が字面に出ないまま変数を書き換えうる文 (eval、source、`. ./env.sh`)。`.` は、後ろに読むファイルの語が続くときだけ
# (`git add . && …`、`grep x . | …`、`find . -name …`、`ls . 2>&1` の `.` は引数)
INDIRECT_SET = re.compile(r"\b(?:eval|source)\b|(?<![^\s;&|(){}'\"])\.[ \t]+(?!-(?!-[ \t])|\d*>|<(?!\())[^\s;&|)]")
NUMBER = re.compile(r"^\d+(?:\.\d+)?[smhd]?$")
SLASH_OPT = re.compile(r"^/[A-Za-z]{1,3}$")
_AI_CU_NAME = r"ai[-_]cu(?:-[0-9a-f]{8,})?"  # EXT_NAME と _EDGE_NAME も同じ字から組む (D-215、D-220)
BIN_NAME = re.compile("^" + _AI_CU_NAME + "$")
# 検証を通した release ビルドの起動 (D-051)。パスの区切りは / に揃えて小文字で比べる
RELEASE_PATH = re.compile(r"(?:^|/)target/release/ai[-_]cu(?:\.exe)?$")
# リポジトリの根 (このファイルの 2 つ上)。実入力を通す release はこの下の target/release のものだけ (_release_kind。D-219)
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
# 作業ディレクトリを移す頭の語 (`cd..`・`cd\`・`cd>/dev/null` は後ろに字が続く) と、行き先に数えないオプションとリダイレクトの語 (_moves_away。D-219)
CHDIR_HEAD = re.compile(r"^(?:cd|chdir|pushd|popd|sl|set-location|push-location|pop-location)(?=$|[./\\~<>])", re.I)
CHDIR_OPTS = ("--", "-literalpath", "-path")
REDIRECT_WORD = re.compile(r"^(?:\d*|&|\*)>{1,2}(.*)$")  # group 1 は繋いだ先 (`>/dev/null`)。空なら次の語が先
# 実入力のテストを走らせる印と、テストの実行ファイルのパス (_runs_ignored_tests。D-219)
IGNORED_FLAGS = ("--ignored", "--include-ignored")
TEST_BINARY = re.compile(r"(?:^|/)deps/[^/]+$")
# release ビルドからの実入力を通す、セッション単位の opt-in。利用者が Claude Code を起動するシェルで設定する
OPT_IN_ENV = "AI_CU_MANUAL_CHECK"
PATHLIKE = re.compile(r"[./\\:\d]")
AI_CU_IN_TEXT = re.compile(r"(?:^|[\s\"'\\/(`{=])ai-cu(?:\.exe)?(?=[\s\"')`};,|&]|$)", re.I)
DYNAMIC_CALL = re.compile(r"(?<!&)&(?!&)\s*\([^)]{0,300}ai-cu", re.I)
# Bash の道具では、& が文字列の頭か区切りの直後にある形 (ほとんどが bash の文法に無い、PowerShell の書き方。`ls |& (…)` は偽陽性) と、
# PowerShell の名前がどこかにあるコマンドだけに DYNAMIC_CALL を当てる (_dynamic_call。D-223)
LEADING_CALL = re.compile(r"(?:\A|[;&|({\n])[^\S\n]*(?<!&)&(?!&)\s*\(")
POWERSHELL_TEXT = re.compile(r"pwsh|powershell", re.I)
# 行の継続 (D-193)。改行の直前に続くエスケープの字が奇数のときだけ継続で、最後の 1 字と改行を消す (group 1 は残す)
CONT_BASH = re.compile(r"(?<!\\)((?:\\\\)*)\\\r?\n")  # bash の \ + 改行: 前後の字を繋ぐ
CONT_PWSH = re.compile(r"(?<!`)((?:``)*)`\r?\n")  # PowerShell のバッククォート + 改行: 語の切れ目は残す
# 道具ごとの (形, 置き換え, 消す場所の引用符の状態)。bash は二重引用符の中の \ + 改行も消し、PowerShell は引用符の外だけ。
# 道具が分からない (None。cmd の中など) ときは両方。Monitor は Bash と同じシェルの環境で走る
_BASH_CONT = (CONT_BASH, "", (None, '"'))
_PWSH_CONT = (CONT_PWSH, " ", (None,))
CONT_RULES = {"Bash": (_BASH_CONT,), "Monitor": (_BASH_CONT,), "PowerShell": (_PWSH_CONT,)}
# 拡張子の無い名前に OS やシェルが補いうる拡張子。ai-cu という名前のフォルダの判定 (D-165。PATHEXT も足す) と、起動の名前の
# 拡張子を外す読み (EXT_NAME。D-215)、名前の端を落とす読み (_EDGE_NAME。D-220) が使う。足すと名前の読みも広がる (`.js` を足すと `node.js` の字まで node に替わる)
LAUNCH_EXTS = (".exe", ".com", ".bat", ".cmd", ".ps1")
# .exe 以外の起動の拡張子が付いた、知っている名前 (`npx.cmd`、`cargo.bat`、`python3.13.bat`)。group 1 は ai-cu の名前、group 2 は
# 頭の表の名前。拡張子を外した字を足して読む (_ext_variants。D-215)。名前は表から組むので、表に足した頭も読む (英字で始まらない
# `.` と `!` はファイルの名前にならないので除く)。境目は CARGO_IN_TEXT と同じ (`my-cargo.cmd`、`cargo.cmd.txt` は当たらない)
EXT_HEADS = sorted(
    n for n in {"cargo", "find", "pyw", *LAUNCHERS, *SHELLS, *TEXT_WRAPPERS, *RUN_WRAPPERS, *CODE_RUNNERS, *SCRIPT_RUNNERS, *LATE_HEADS}
    if n[0].isalpha()
)
_HEAD_NAMES = "|".join(map(re.escape, EXT_HEADS)) + "|" + _PYTHON_NAME  # 頭の表の名前。_EDGE_NAME も使う (D-220)
EXT_NAME = re.compile(
    r"(?<![\w.-])(?:(" + _AI_CU_NAME + r")|(" + _HEAD_NAMES + r"))\.(?:"
    + "|".join(re.escape(e[1:]) for e in LAUNCH_EXTS if e != ".exe")
    + r")(?![\w.-])", re.I)
FD_DUP = re.compile(r"[0-9]?>&[0-9]")  # 2>&1 などの記述子の写し (段の繋ぎではない)
# リダイレクトの先の語 (group 1): 引用した部分、エスケープした字、引用しない字の続き (D-270)。引用符の外の `>` の位置から読む
# (_redirects_to_ai_cu)。エスケープした `>` は語を切る (その `>` からも読むので漏れない)
_TARGET = r""">[>|&]?[%s]*((?:"[^"]*"|'[^']*'|\\[^\n>]|[^%s;&|<>"'])+)"""
REDIRECT_TARGETS = [re.compile(_TARGET % (b, b)) for b in (r"\s", r" \t\r\n")]  # bash は全角の空白などで語を切らず、PowerShell は切る
TARGET_CLOSERS = ")]},"  # 先の語の後ろに続きうる囲みの閉じ (PowerShell の `(ls x 2>$null)`)
TARGET_NULL = re.compile(r"\$null(?:[" + re.escape(TARGET_CLOSERS) + r"].*)?", re.I | re.S)  # PowerShell の捨て先
TARGET_VALUE = re.compile(r"\$[^/\\'\"]*")  # 引用符も区切りも無い変数だけの先。PowerShell は `$f.FullName` をプロパティの値と読む
TARGET_EXPANDS = re.compile(r"[$*?\[`" + MARKS + "]")  # 書き込み先の名前で、展開すると別の字になりうる字と、畳んだ置き換えの印 (`${X/a/b}` の中の / で名前を切らない)
TARGET_EXT = re.compile(r"\.[A-Za-z0-9_]+")  # 字面で決まる拡張子
ESCAPES = "\\`"  # bash の \ と PowerShell のバッククォート。引用符の走査で道具を問わず見る (D-193)。語の走査でも見る (D-197)。置き換えの走査 (道具ごと。D-198) と、シェルごとの引用符の読み (SHELL_QUOTES。D-222、D-224) は 1 字だけを見る (_skip_chars)。
# ヒアドキュメントの終わりの語 (_shell_word) も別で、bash の \ だけを見る (D-206)
# コメントの読み (D-222) と、エスケープした区切りで切らない読み (D-224) に重ねる、シェルごとの引用符の読み (_scan の引数): PowerShell はバッククォートだけ、bash は \ だけをエスケープと
# 読み、$' を ANSI-C の引用と読む。道具の名前では選ばず、どちらも足す
SHELL_QUOTES = ({"escape": "`"}, {"escape": "\\", "ansi": True})
# PowerShell が引用符として読む Unicode の字 (D-193)。単と二重は字ごとに決まっていて、ASCII の同じ種類の引用符とも対になる (D-221)
UNICODE_SINGLE, UNICODE_DOUBLE = "‘’‚‛", "“”„"
UNICODE_QUOTES = UNICODE_SINGLE + UNICODE_DOUBLE
ASCII_QUOTES = str.maketrans(dict.fromkeys(UNICODE_SINGLE, "'") | dict.fromkeys(UNICODE_DOUBLE, '"'))
# 引数を外から足しうる区切り (D-194): 置き換え (バッククォート、$( ))、PowerShell のかっこの式とスクリプトブロック、
# bash の波かっこの展開と ${VAR}。走査はバッククォートの開きと閉じを分けない
OPENERS = ("`", "$(", "(", "{")
SEP_CHARS = ";&|(){}`"  # 段の区切りの 1 字 (改行と $( を除く)。_scan・NAIVE_SEP・ESC_SEP はこれから組む (D-200)
NAIVE_SEP = re.compile("([" + re.escape(SEP_CHARS) + r"\n]|\$\()")
DRIVE_ABS = re.compile(r"^[A-Za-z]:[\\/]")
# 読むだけのコマンド (_read_plain。D-269) の許可表。表に無いものがあれば緩めないので、足すときは、その道具が引数で別の
# コマンドを走らせたり、名前を選んでファイルを書いたりしないかを確かめる
PLAIN_GREP = frozenset({"grep", "egrep", "fgrep"})
PLAIN_HEADS = PLAIN_GREP | {"cd", "echo", "cat", "head", "tail", "cut", "wc", "ls", "tr", "mkdir", "sort", "uniq", "sed", "git"}
PLAIN_GIT = frozenset({"diff", "log", "show", "status"})
# 長いオプションは grep ではこれだけ (同じ名前で動きうる ugrep の --filter と --pager は、値をコマンドとして走らせる)
PLAIN_GREP_LONG = re.compile(r"--(?:(?:include|exclude|exclude-dir|color)(?:=.*)?)?", re.S)
# grep の引数 (引用符を残した字) で、展開しても 1 語のままで、頭の字も変わらないもの。値は追わない: 展開がある語は、
# ふつうの字で始まる 1 つの二重引用だけ (`$X` や `"$X"` は --filter=… に、`a$X` は 2 語になりうる)。頭 (空の引用符と - の後ろも) の * ? [ はファイル名になる
PLAIN_GREP_WORD = re.compile(r"""(?!(?:''|""|'--?'|"--?"|\\?-)*[*?\[])(?:[^$'"\\]|\\.|'[^']*'|"(?:[^"\\$]|\\.|\$(?![\w{@*#?!$-]))*"|\$(?![\w{@*#?!$-]))*|"[^"\\$-](?:[^"\\]|\\.)*\"""", re.S)
PLAIN_ASSIGN = re.compile(r"(?:[A-Za-z][A-Za-z0-9]?|PYTHONIOENCODING|PYTHONUTF8)=")  # 道具の動きを変えない名前 (PATH や GIT_… は不可)
PLAIN_TARGET = re.compile(r"/dev/null|(?:.*/)?[A-Za-z0-9_-]+\.(?:log|txt|json|out|err|diff)", re.S)  # 起動できない名前の書き込み先
PLAIN_SED = re.compile(r"[0-9]+(?:,[0-9]+)?p")
# bash の字句を前から 1 つずつ読む形。どれにも当たらない字 (かっこ、波かっこ、バッククォート、$( 、単独の &、コメントなど) が
# あれば読むのをやめる。二重引用符の中と $ の後ろの行の継続も読まない (bash は継続を消してから $( や --output と読む)
PLAIN_LEX = re.compile(
    r"(?P<cont>\\\n)"
    r"|(?P<blank>[ \t]+)"
    r"|(?P<sep>&&|\|\||[;|\n])"
    r"|(?P<dup>(?:2>&1|1?>&2)(?=[\s;|]|$))"
    r"|(?P<redir>[0-9]*(?:>>?|<)(?![<>&|(]))"
    r"|(?P<dq>\"(?:[^\"\\$`]|\\[^\n]|\$(?!\\\n|[({\['\"])|\$\{\w+\})*\")"
    r"|(?P<sq>'[^']*')"
    r"|(?P<plain>(?:[^\s\"'\\$`;&|()<>{}#]|\\[^\n]|\$(?!\\\n|[({\['\"])|\$\{\w+\}|(?<=[^\s;&|])#)+)"
)
LONE_CR = re.compile(r"\r(?!\n)")  # 単独の CR (CR LF の CR を除く)。PowerShell は改行と同じに読む (_cr_variants。D-203)
# bash のヒアドキュメントの開き (<<<  のヒアストリングを除く)。group 1 は <<- の -。終わりの語は _shell_word で読む
# (語の途中の引用 <<E"OF"、空白を含む引用 <<'E O' も。_heredoc_openers。D-204、D-206)
HEREDOC = re.compile(r"(?<!<)<<(?!<)(-?)[ \t]*")
# D-204 の開きの読み (語は英数字だけ。引用符の中や閉じない引用の語も開きと読む)。D-206 の読みに足して残す (_heredoc_texts)
HEREDOC_D204 = re.compile(r"(?<!<)<<(?!<)(-?)[ \t]*(\\?)(['\"]?)([A-Za-z_][\w.-]*)\3")
# PowerShell のヒアストリングの開き (行の最後の @' か @")。終わりは行の頭の '@ か "@ (_herestring_variants。D-206)
HERESTRING = re.compile(r"@(['\"])[ \t]*$")
BLANKS = " \t\r\n"  # 語の切れ目 (shlex と同じ集合。D-197)
WORD_HEAD = BLANKS + ";&|()<>`"  # この字の直後の # は bash の語の頭 (コメントの読みの "word"。D-202。シェルごとの読みではエスケープした字の直後を除く。_quote_states、D-222)。名前の後ろの切れ目 (EDGE_DOTS) と引用符の開きの前 (EDGE_HEAD) にも使う (D-220)
WORD_END = BLANKS + ";&|()<>"  # 引用符の外でシェルの語を終える字 (_shell_word。WORD_HEAD と違い ` で終えない: 終わりの語の ` はただの字)
COMMENT_MODES = ("word", "any")  # コメントの読みの 2 つ (_comment_start。D-202)
# エスケープの読み (D-197)。エスケープの字の集合は ESCAPES の 1 か所 (ヒアドキュメントの終わりの語の _shell_word (D-206) と、シェルごとの引用符の読みの SHELL_QUOTES (D-222) を除く)
_ESC = "[" + re.escape(ESCAPES) + "]"
ESC_BEFORE = re.compile(_ESC + r"[\s'\"]")  # エスケープで語の切れ目や引用符の読みが変わりうる
ESC_IN_DQ = re.compile(_ESC + "([" + re.escape(ESCAPES) + "'\"])")  # 二重引用符の中で、エスケープが外れる字
ESC_ANY = re.compile(_ESC + "(.)", re.S)  # 引用符の外は、どの字でも外れる
ESC_QUOTE = re.compile(_ESC + "['\"]")  # エスケープした引用符 (_payload_texts。D-217)
# リダイレクトを除く読み (_without_redirects。D-271)。group "keep" は引用した部分とエスケープした字 (そのまま残す)。ほかは、記述子の
# 数字か `*`、記号、先の語 (`> "a b"/o.log`。無ければ記号だけ) を 1 つに取る。`<#` は PowerShell のコメントの頭なので記号と読まない
_REDIRECT = r"""(?P<keep>%(q)s)|(?:(?<!\S)(?:[0-9]+|\*))?(?:>|<(?!\#))(?:[ \t]*(?:%(q)s|[^%(b)s;&|<>"'])+)?"""
REDIRECTS = {  # 鍵は、エスケープの字を読むか (_tokens の mode と同じ分け)
    False: re.compile(_REDIRECT % {"b": re.escape(BLANKS), "q": r"""\"[^"]*"|'[^']*'"""}),
    True: re.compile(_REDIRECT % {"b": re.escape(BLANKS), "q": r"""\$'(?:\\.|[^'\\])*'|"(?:%s.|[^"\\`])*"|'[^']*'|%s.""" % (_ESC, _ESC)}, re.S),
}
# 段の走査が区切りの字で切ってしまうリダイレクト (_redirect_variants。D-271)。REDIRECT_DUP は記述子の写しと閉じ (`>&-`、`10>&1`、
# `<&3-`、PowerShell の `*>&1`) と、記述子を受け取る変数 (`{fd}>` の `{fd}`)。REDIRECT_JOINED は `&>`、`&>>`、`>|`、`>& 先`。
# BRACED_TARGET は先の語 (`> {a}.log` の波かっこは、bash では名前の字)。段に分ける前の字を読むので、語の読み (mode) で分けた REDIRECTS や、
# 緩めを外す側に倒す REDIRECT_TARGETS (D-270) とは語の終わりが違う
REDIRECT_DUP = re.compile(r"(?:(?<!\w)[0-9]+|(?<!\S)\*)?[<>]&(?:[0-9]+-?|-)(?=['\"`]*(?:[\s;&|()<>]|$))|(?<![^\s;&|(])\{\w+\}(?=[<>])")
PROCESS_SUB = re.compile(r"[<>]\([^()]*\)")  # `> >(tee o.log)`、`< <(ls)`。中身は元の字が読む
REDIRECT_JOINED = re.compile(r"(?<!&)&>>?|([<>])&|>\|")
BRACED_TARGET = re.compile(r"""[<>][ \t]*(?:"[^"]*"|'[^']*'|\\[\s\S]|[^\s;&|()<>"'\\])+""")
QUOTED_OR_VAR = re.compile(r"""\$\{[^{}]*\}|"[^"]*"|'[^']*'""")
ESC_SEP = re.compile(_ESC + "(?:[" + re.escape(SEP_CHARS) + r"]|\$\()")  # エスケープした区切りの字と $( (D-200)
# 名前の端の空白と点を落とす読み (_edge_variants。D-220)。落とす名前は、ai-cu の名前、頭の表の名前、verify.py
# (_runs_ignored_tests が見る) に、起動の拡張子が付いてもよいもの。境目は EXT_NAME と同じ。端の字の後ろの、閉じの引用符の前の
# エスケープ 1 字は許す (`cmd /c "\"<exe> \" click"`)
_EDGE_NAME = (
    r"(?<![\w.-])(?:" + _AI_CU_NAME + "|" + _HEAD_NAMES + r"|verify\.py)(?:\.(?:" + "|".join(re.escape(e[1:]) for e in LAUNCH_EXTS) + r"))?")
_EDGE_CHARS = "[ .]+"
_EDGE_CLOSE = _EDGE_CHARS + "(?=" + _ESC + r"?\1)"
EDGE_DOTS = re.compile("(" + _EDGE_NAME + r")\.+(?=[" + re.escape(WORD_HEAD + "'\"") + "]|$)", re.I)  # 点だけの端は引用符の外でも
# 引用符の中の端。どの引用符も開きと読む形と、語の頭にあって直後が空白でない引用符だけを開きと読む形
EDGE_QUOTED = re.compile(r"(['\"])((?:(?!\1)[\s\S])*?" + _EDGE_NAME + ")" + _EDGE_CLOSE, re.I)
EDGE_HEAD = re.compile("(?<![^" + re.escape(WORD_HEAD + "=") + r"])(['\"])(?!\s)((?:(?!\1)[\s\S])*?" + _EDGE_NAME + ")" + _EDGE_CLOSE, re.I)
# 引用符を頭から対にして読む形。中身 (group 2) の終わりの端を EDGE_END で落とす
QUOTED = re.compile(r"(['\"])((?:(?!\1)[\s\S])*)\1")
EDGE_END = re.compile("(" + _EDGE_NAME + ")" + _EDGE_CHARS + "(" + _ESC + r"?)\Z", re.I)
# hook の語の切れ目 (BLANKS) でない空白の仲間 (全角空白、NBSP など)。U+001C〜U+001F は PowerShell が空白と読まないので除く
WIDE_BLANK = re.compile(r"[^\S" + re.escape(BLANKS) + r"\x1c-\x1f]")
# PowerShell のバッククォートのエスケープ (`` ai`-cu ``)。バッククォートは区切りの字でもあるので、語が段の走査で切れる。
# 後ろに空白以外の字が続けば、エスケープした区切りで切らない分け方 (D-200) も足す (D-201)
ESC_TICK = re.compile(r"`[^\s]")
TICK_ANY = re.compile(r"`(.)", re.S)  # バッククォートのエスケープだけを外す (外した語の読みの bare_tick。D-201)
GIT_BASH_DRIVE = re.compile(r"^/([A-Za-z])(?=/|$)")
DOLLAR_QUOTE = re.compile(r"\$(?=['\"])")  # bash の $'…' と $"…" の $ (語の形を外すときに消す。D-201)

TOOLS = ("Bash", "PowerShell", "Monitor")
# ai-cu の MCP の道具。サブエージェントの呼び出しだけを見る (D-267)。読み取りの道具は src/mcp.rs の READ_ONLY_TOOLS の写しで、
# ずれはテスト (McpTools) が見つける。写しに無い道具は実入力とみなす
MCP_PREFIX = "mcp__ai-cu__"
MCP_READ_ONLY = {"guide", "config", "status", "windows", "shot", "pixel", "find", "tree", "text", "wait_for"}
# 判定が例外で落ちたときに止める名前と、名前を探す前に落とす引用符・エスケープの字 (D-267)
FAILURE_NAMES = re.compile(r"ai[-_]cu|cargo", re.I)  # 下線は target の deps に置かれる名前 (ai_cu.exe)
FAILURE_NOISE = re.compile("[\\\\\"'`^\u2018-\u201f]")

# 1 回の判定の間だけ覚える invocations の結果。語の読みがシェルの入れ子の深さごとに掛かるのを防ぐ (D-197)。
# 段の走査 (_scan) の結果も覚える (鍵の頭は "scan"。D-220)。段の読み (_segment_invocations) と確かな部分 (_settled) も覚える
# (足した字・分け方・語の読みの組が違っても、段の字はほとんど同じになる。D-225)。覚えた並びは、使う側で書き換えない。
# 判定をまたいで覚えないのは、フォルダと manifest の判定がファイルシステムを読むためと、段の読みが _PLACE の cwd を読み、印を立てるため
_MEMO = {}
# 1 回の判定の間だけの置き場 (D-219)。violation が判定のたびに書き直す。cwd は相対のパスの場所、moved は根でない所への移動が
# あった印、ignored は実入力のテストの起動があった印 (どちらも _segment_head が立てる)。印を起動の並びに足さないのは、起動の数を
# 見る所 (開きの読み直し、xargs) の判定を変えないため。scripts は、値が .py のパスだと決まる変数の名前 (_script_vars。D-241)
_PLACE = {"cwd": ROOT, "moved": False, "ignored": False, "scripts": frozenset()}

# 止まった読み取りや --dry-run の書き直し方。REASON と REASON_SUBAGENT が使う (% で埋める文に繋ぐので、% の字を入れない)
_HOW_TO_WRITE = (
    "When arguments come from $( ), backticks, ( ) or { }, "
    "write the subcommand literally before them (and before any quoted value), do not quote the ai-cu "
    "path or an env assignment in front of it (if you must, take the substitution into a variable in an "
    "earlier statement, but never build the ai-cu path itself from a variable or a substitution), and use $( ) "
    "instead of backticks; inside bash -c / powershell -Command, "
    "single-quote the payload; put --dry-run/--help before any value that ends with a backslash or "
    "backtick (D-194, D-197). "
    "--dry-run/--help count only before the first `--`. After xargs, write the subcommand literally and do not use "
    "-I; after find -exec, do not use {}. "
    "start (Start-Process) and inline code (node -e, python -c, ...) that mention ai-cu are denied even "
    "with --dry-run: invoke the ai-cu path directly instead (D-207). "
)

# サブエージェントに返す理由。opt-in や --ignored を勧めない (D-219)
REASON_SUBAGENT = (
    "Subagents must not send real input: ai-cu real-input subcommands and the ignored tests (`cargo test -- --ignored`, "
    "`verify.py --ignored`) are denied here, whatever the session settings. Leave them to the main agent and report what needs "
    "to be run. Allowed: `cargo test` (mock backend), --dry-run, and the read-only subcommands: %s (config: %s only). "
    + _HOW_TO_WRITE
    + "See D-219 in docs/decisions.md."
) % (", ".join(sorted(READ_ONLY)), ", ".join(sorted(CONFIG_READ)))

REASON = (
    "ai-cu real-input subcommand is denied here (it moves the real mouse/keyboard). "
    "Real input is allowed only through the verified release build, invoked by its path "
    "target/release/ai-cu.exe after the full /verify sequence, with the user's GO, and only in a "
    "session the user started with the environment variable %s set (D-051); "
    "the path must be the one in this repository's root: relative from the root, or its literal absolute path (use the absolute "
    "path when the command contains cd, or when the working directory is not the root) (D-219); "
    "`cargo run` and target/debug builds are denied. Otherwise use `cargo test` (mock backend), "
    "the fixture-only `cargo test -- --ignored`, or add --dry-run. Read-only subcommands allowed "
    "for any build: %s (config: %s only). "
    + _HOW_TO_WRITE
    + "See D-006, D-013, D-051 and D-219 in docs/decisions.md."
) % (OPT_IN_ENV, ", ".join(sorted(READ_ONLY)), ", ".join(sorted(CONFIG_READ)))

# サブエージェントが ai-cu の MCP の道具から打つ実入力に返す理由 (D-267)
REASON_MCP = (
    "Subagents must not send real input: this ai-cu MCP tool moves the real mouse/keyboard or changes windows or the clipboard. "
    "Leave it to the main agent and report what needs to be done. Allowed here: dry_run: true, and the read-only tools: %s. "
    "See D-219 and D-267 in docs/decisions.md."
) % ", ".join(sorted(MCP_READ_ONLY))

# hook の判定が例外で落ちたときに返す理由 (D-267)
REASON_FAILURE = (
    "The real-input guard hook (.claude/hooks/guard_real_input.py) failed while judging this command, and the command mentions "
    "ai-cu or cargo, so it is denied. This is a bug in the hook, not a verdict on the command: tell the user, and reproduce it "
    "with python .claude/hooks/test_guard_real_input.py. Simpler quoting may avoid it. See D-267 in docs/decisions.md."
)


def _is_release_path(tok):
    """`target/release/ai-cu(.exe)` へのパス (相対でも絶対でも) の字面か。外した語の読みで外して初めて release の
    パスになった語 (印 BARE) は偽 (D-201)。場所は見ない (起動の種類を決めるのは _release_kind。D-219)。"""
    if BARE in tok:
        return False
    p = _unquote(tok).replace("\\", "/").lower()
    return RELEASE_PATH.search(p) is not None


def _release_kind(tok, tool):
    """ai-cu の名前の語 tok の起動の種類 (D-219)。根の target/release のものだけを release と見て、絶対のパスなら 'release'、
    相対のパスを cwd と組んで根のものなら 'relative' (移動の印があれば実入力を通さない。violation)。ほかの場所と、場所が字面で
    決まらない語 (_place_unknown) は 'direct'。字面で比べるだけで、リンクやファイルの中身は見ない。"""
    if not _is_release_path(tok) or _place_unknown(_unquote(tok)):
        return "direct"
    p = _absolute_local(tok, tool)
    kind = "release" if p else "relative"
    if p is None:
        p = _unquote(tok)
        if DRIVE_ABS.match(p) or p[:1] in "/\\":  # UNC、`/tmp/…`、Bash の引用符の無い `D:\…` (\ が消えて起動できない)
            return "direct"
    folder = ntpath.dirname(ntpath.join(_PLACE["cwd"], p))
    return kind if _same_dir(folder, ntpath.join(ROOT, "target", "release")) else "direct"


def _place_unknown(word):
    """パスにシェルが展開する字があるか。パスを組む前に見る (normpath は `$X/..` を消して、根に畳んでしまう。D-219)。"""
    return word[:1] == "~" or any(c in word for c in "$%*?`" + MARKS)


def _same_dir(a, b):
    """2 つのパスが字面で同じフォルダか (区切り、`..`、大文字小文字をそろえて比べる)。"""
    return ntpath.normcase(ntpath.normpath(a)) == ntpath.normcase(ntpath.normpath(b))


def _moves_away(toks, tool):
    """段の頭からの語 toks が、根でない所への移動 (cd の類) か (D-219)。行き先の語が 1 つで字面で根なら偽。段の頭だけで見るので、
    値の中の cd (`type "cd foo"`) は数えない。移動の順番は見ない (起動の後ろの cd と、サブシェルに閉じた cd も数える。止める側)。"""
    head = _unquote(toks[0])
    m = CHDIR_HEAD.match(head)
    if m is None:
        return False
    if m.end() < len(head):  # cd..、cd\、cd>/dev/null
        return True
    dest, k = [], 1
    while k < len(toks):
        w = _unquote(toks[k])
        if w.startswith("#"):  # コメント
            break
        r = REDIRECT_WORD.match(w)
        if r:
            k += 0 if r[1] else 1
        elif w.lower() not in CHDIR_OPTS:
            dest.append(toks[k])
        k += 1
    if len(dest) != 1 or _place_unknown(_unquote(dest[0])):
        return True
    p = _absolute_local(dest[0], tool)
    if p is None:  # エスケープを外した読みは PowerShell の `\` を落とす (`cd D:srcrepo`)。元の字が別の場所の絶対のパスなら、元の読みが止める
        return _squeeze(_unquote(dest[0])) != _squeeze(ROOT)
    return not _same_dir(p, ROOT)


def _squeeze(p):
    """区切りをすべて除いた小文字の字 (_moves_away の、`\\` が落ちた語との比べ)。"""
    return p.replace("\\", "").replace("/", "").lower()


def _runs_ignored_tests(toks, head, runner):
    """段の頭からの語 toks が、実入力のテスト (#[ignore]) を走らせるか (D-219): cargo test の --ignored、テストの実行ファイル
    (deps/ の下) の --ignored、scripts/verify.py の --ignored (argparse が受ける省略も)。head は頭の basename、runner は実行器の名前。
    印を見るスクリプトの名前を足したら、_EDGE_NAME にも足す (端に空白や点のある名前を読むため。D-220)。"""
    words = [re.split("[<>]", _unquote(t), maxsplit=1)[0] for t in toks]  # `--ignored>a.log` は印とリダイレクト
    if head == "cargo":
        k = _cargo_sub_index(toks[1:]) + 1
        return k < len(words) and words[k] in ("test", "t") and _asks_ignored(words[k + 1:])
    if TEST_BINARY.search(words[0].replace("\\", "/")):
        return _asks_ignored(words[1:])
    if head == "verify.py" or runner in SCRIPT_RUNNERS:
        at = next((k for k, t in enumerate(toks) if _basename(t) == "verify.py"), None)
        return at is not None and any(len(w) > 2 and "--ignored".startswith(w) for w in words[at + 1:])
    return False


def _asks_ignored(words):
    """テストの引数が #[ignore] のテストを走らせるか (--list は名前を出すだけ)。"""
    return any(w in IGNORED_FLAGS for w in words) and "--list" not in words


def manual_check_enabled(environ=None):
    """利用者がセッション単位で opt-in しているか (この hook のプロセスの環境変数で見る)。"""
    env = os.environ if environ is None else environ
    return bool((env.get(OPT_IN_ENV) or "").strip())


def _unquote(tok):
    return tok.strip().strip("\"')").replace(BARE, "")


def _basename_start(word):
    """語の basename の始まりの位置 (最後の `/` か `\\` の後ろ。無ければ 0)。区切りの規則はここ 1 か所 (D-208)。"""
    return max(word.rfind("/"), word.rfind("\\")) + 1


def _basename(tok):
    """語の basename (小文字、.exe を除く)。.cmd などの他の拡張子はここで外さず、外した字を足して読む (_ext_variants。D-215)。"""
    u = _unquote(tok)
    t = u[_basename_start(u):].lower()
    return t[:-4] if t.endswith(".exe") else t


def _dequote(text, esc=None):
    """語の途中の引用符と $'・$" の $ を外した字。esc が "all" なら続けてエスケープの字 (\\ とバッククォート) も、"tick" なら
    バッククォートだけを外す (PowerShell の `target\\debug\\ai`-cu.exe` の \\ はパスの区切り)。外した語の読み (D-201) の 1 か所
    (ヒアドキュメントの終わりの語は bash の規則で _shell_word が別に読む。D-206)。"""
    t = "".join(c for c in DOLLAR_QUOTE.sub("", text) if c not in "'\"")
    if esc == "all":
        return ESC_ANY.sub(r"\1", t)
    return TICK_ANY.sub(r"\1", t) if esc == "tick" else t


def _word_forms(text):
    """文字列の形の並び: 今の字、引用符を外した字、エスケープの字も外した字、バッククォートだけを外した字 (重複を除く。
    今の字が先。D-201)。包みの本文とリダイレクトの先の判定 (どれかの形で当たれば当たり) に使う。"""
    return list(dict.fromkeys([text, _dequote(text), _dequote(text, "all"), _dequote(text, "tick")]))


def _has_ansi_c(text):
    """bash の ANSI-C の引用 ($'…') の読みを足す引き金 (D-201)。段の走査・語の読みの並び・bare_esc と bare_tick の分け方は
    ここを見る (シェルごとの読みの SHELL_QUOTES は、引き金を見ずに読む。D-222)。"""
    return "$'" in text


def _basenames(tok):
    """語の形 (_word_forms) ごとの basename (D-201)。"""
    return list(dict.fromkeys(_basename(f) for f in _word_forms(_unquote(tok))))


def _naive_split(command):
    """引用符を無視して全部の区切りで分けた (段, その後ろの区切り) の並び。区切りごとに分ける (続く区切りの間は空の段)。"""
    parts = NAIVE_SEP.split(command)
    return [(parts[i], parts[i + 1] if i + 1 < len(parts) else None) for i in range(0, len(parts), 2)]


def _comment_start(command, i, mode="any"):
    """位置 i の字が、引用符の外ならコメントを始めるか: "block" (PowerShell の <# から #> まで。位置を問わない)、"line"
    (# から行末まで)、None。mode が "word" なら # は bash の語の頭 (文字列の頭か、直前が WORD_HEAD) だけ、"any" なら
    直前の字を問わない (PowerShell は式の中なら ] や変数名の直後の # もコメントにする)。2 つを別の読みにするのは、
    "any" だけだと語の途中の # (a#b、URL) から行末を捨て、その後ろの起動を見失うため。どちらも読みを足す側の判定 (D-202)。
    エスケープした字の直後の # (`a\\ #b`) の例外は、シェルごとの読みのときだけ _quote_states が決める (D-222)。"""
    if command.startswith("<#", i):
        return "block"
    if command[i] != "#":
        return None
    return "line" if mode == "any" or i == 0 or command[i - 1] in WORD_HEAD else None


def _ansi_c_opens(command, i, glued):
    """位置 i の ' が bash の ANSI-C の引用 ($') を開くか: 直前に続く $ が奇数個。glued (エスケープで読み飛ばした字の直後の位置) より
    前の $ は数えない (`\\$'a\\'` の $ はただの字、`$$'a\\'` の $$ は PID。D-222)。"""
    k = i
    while k > 0 and k != glued and command[k - 1] == "$":
        k -= 1
    return (i - k) % 2 == 1


def _skip_chars(escape):
    """次の 1 字を読み飛ばすエスケープの字。escape が文字列なら (SHELL_QUOTES のシェルごとの読み) その字だけ、そうでなければ ESCAPES。
    引用符の状態 (_quote_states) と段 (_scan_text) が同じ字を読み飛ばすように、決めるのはここ 1 か所 (D-224)。"""
    return escape if isinstance(escape, str) else ESCAPES


def _quote_states(command, strict=True, escape=False, ansi=False, comments=False):
    """各位置の字を読む前の引用符の状態 (None・'・") の並び。段を分ける引用符の走査はここ 1 か所
    (D-193。語を分ける走査は _tokens (D-197)、置き換えの入れ子の走査は _fold_substitutions (D-198))。
    開閉を字面から決められない形は None: 閉じていない引用符、エスケープした引用符 (引用符の外の \\" \\' `" `'、
    二重引用符の中の \\" `")、引用符の外の $' (bash の ANSI-C の引用。中の \\' がエスケープになる)。
    エスケープの字は道具を問わず \\ とバッククォートの両方を見る (決められない側に倒れるだけ)。
    PowerShell が引用符として読む Unicode の引用符 (‘ ’ ‚ ‛ “ ” „) がどこかにあれば None。
    strict が偽なら近似の走査 (D-192 までの読み): エスケープと Unicode の引用符を普通の字と読み、閉じていないときだけ None。
    escape が真なら (strict は偽として) 単引用符の外のエスケープの字が次の 1 字を読み飛ばす近似の走査 (奇数のエスケープした
    引用符で D-192 までの読みが閉じないときのため。D-193)。エスケープした区切りで切らない段の走査 (_scan の keep_escaped。
    D-200) も、この escape の読みの状態を使う。
    ansi が真なら (strict は偽として) 引用符の外の $' を bash の ANSI-C の引用と読み、その中では \\ が次の 1 字を読み飛ばす
    (`X=$'a\\';b' ai-cu run` の \\' で閉じない。D-201)。状態は普通の単引用符と同じ ' で返す。
    comments が "word" か "any" なら (COMMENT_MODES)、引用符の外のコメント (_comment_start のその mode) の字の状態を "#" で返し、その中の引用符・エスケープの字は
    読まない (`echo a # it's<改行>ai-cu run … # it's` の ' を対にしない。D-202)。行のコメントの終わりの改行は None。
    Unicode の引用符も、厳密な走査 (strict) のコメントの読みでは、コメントの中のものは見ず、コメントの外にあるときだけ None を返す。
    escape が文字列なら (SHELL_QUOTES のシェルごとの読み。D-222)、ESCAPES の代わりにその字だけが次の 1 字を読み飛ばす。
    読み飛ばした字の直後の # を "word" のコメントの頭と読まず、$' は _ansi_c_opens で決める。Unicode の引用符はただの字と読む
    (ASCII に替えた字は _quote_variants が別に読む)。keep_escaped と重ねたときは、_scan_text の段も同じ字だけを読み飛ばす
    (_skip_chars。D-224)。"""
    if strict and not escape and not ansi and not comments and any(ch in UNICODE_QUOTES for ch in command):
        return None
    strict = strict and not escape and not ansi
    exact = isinstance(escape, str)  # シェルごとの読み (SHELL_QUOTES。D-222)
    skips = _skip_chars(escape)
    states, q, n, skip, dollar, rem, start, glued = [], None, len(command), False, False, None, 0, -1
    for i, c in enumerate(command):
        nxt = command[i + 1] if i + 1 < n else ""
        if q == "#" and rem == "line" and c == "\n":  # 行のコメントは改行の前まで (D-202)
            q = rem = None
        if q is None and comments and not skip:
            # エスケープした字の直後の # は語の途中 (`a\ #b`)。"any" の読みは今までどおり捨てる (D-222)
            rem = None if i == glued and comments == "word" and c == "#" else _comment_start(command, i, comments)
            if rem:
                q, start = "#", i
        states.append(q)
        if strict and comments and q != "#" and c in UNICODE_QUOTES:
            return None  # コメントの読みでは、コメントの外の Unicode の引用符だけを決められない形と読む (D-202)
        if q == "#":
            if rem == "block" and c == ">" and i >= start + 3 and command[i - 1] == "#":  # <# の # は閉じに数えない
                q = rem = None
            continue
        if skip:
            skip = False
            glued = i + 1 if exact else -1  # 読み飛ばした字の直後の位置
        elif escape and q != "'" and c in skips:
            skip = True
        elif q == "'":
            if dollar and c == "\\":
                skip = True
            elif c == "'":
                q, dollar = None, False
        elif q == '"':
            if strict and c in ESCAPES and nxt == '"':
                return None
            if c == '"':
                q = None
        elif strict and ((c in ESCAPES and nxt in "'\"") or (c == "$" and nxt == "'")):
            return None
        elif c in "'\"":
            q = c
            # exact でなければ _tokens の mode ansi と同じ判定 (片方を変えたら両方。D-201)
            dollar = ansi and c == "'" and (_ansi_c_opens(command, i, glued) if exact else i > 0 and command[i - 1] == "$")
    return None if q not in (None, "#") else states  # 終わりまで続くコメントは閉じていると読む (D-202)


def _scan(command, strict=True, escape=False, keep_escaped=False, ansi=False, comments=False):
    """_scan_text の結果を 1 回の判定の間だけ覚える (同じ中身を、足した字と入れ子の数だけ走査しないため。D-220)。
    返す並びは覚えたものなので、使う側で書き換えない。"""
    key = ("scan", command, strict, escape, keep_escaped, ansi, comments)
    if key not in _MEMO:
        _MEMO[key] = _scan_text(*key[1:])
    return _MEMO[key]


def _scan_text(command, strict, escape, keep_escaped, ansi, comments):
    """引用符の外で ; & | 改行 ( ) { } ` $( を境に分け、(段, その後ろの区切り) の並びを返す (最後の段の区切りは None)。
    "..." の中では ` と $( だけで分ける。区切りは 1 文字か `$(`。引用符の開閉を決められなければ (_quote_states) None。
    keep_escaped が真なら (escape も真として) 単引用符の外のエスケープの字を次の 1 字と一緒に段に入れ、区切りと読まない
    (`X=a\\;b ai-cu run` を 1 段に読む。D-200)。escape が文字列なら、その字だけを読み飛ばす (_skip_chars。D-224)。escape だけが真の走査 (D-193 の近似) はエスケープした区切りで切ったまま。
    ansi は引用符の状態を ANSI-C の引用の読みで取る (_quote_states。D-201)。
    comments が真なら、コメント (_quote_states の状態 "#") の字を空白に替えて段に入れる (区切りにも引用符にもしない。D-202)。"""
    escape = escape or keep_escaped
    states = _quote_states(command, strict, escape, ansi, comments)
    if states is None:
        return None
    skips = _skip_chars(escape)  # _quote_states と同じ字 (D-224)
    segs, cur, i, n = [], [], 0, len(command)
    while i < n:
        c, q = command[i], states[i]
        nxt = command[i + 1] if i + 1 < n else ""
        if q == "#":
            cur.append(" ")
        elif keep_escaped and q != "'" and c in skips:  # _quote_states の escape の読み飛ばしと同じ位置 (片方を変えたら両方。コメントの中は上の枝で読まない。D-202)
            cur.append(command[i:i + 2])
            i += 1  # 次の 1 字も読んだ (下の i += 1 と合わせて 2 字進む)
        elif q == "'" or (q is None and c in "'\""):
            cur.append(c)
        elif q == '"':
            if c == "`" or (c == "$" and nxt == "("):
                segs.append(("".join(cur), "$(" if c == "$" else c))
                cur = []
                i += 1 if c == "$" else 0
            else:
                cur.append(c)
        elif c in SEP_CHARS or c == "\n":
            segs.append(("".join(cur), c))
            cur = []
        elif c == "$" and nxt == "(":
            segs.append(("".join(cur), "$("))
            cur = []
            i += 1
        else:
            cur.append(c)
        i += 1
    segs.append(("".join(cur), None))
    return segs


def segmentations(command):
    """段の分け方の並び。分け方は (段, その後ろの区切り) の並び (最後の段の区切りは None。D-194)。
    引用符の外で ; & | 改行 ( ) { } ` $( を境に分ける。"..." の中では ` と $( だけで分ける。
    引用符の開閉を決められない (閉じていない、エスケープした引用符、$'、Unicode の引用符) ときは推測せず、
    全部の区切りで分ける素朴な分け方と、近似の走査 (エスケープを普通の字と読む) の両方を返す。素朴な分け方だけだと、
    引用した値 (--config "a;b.toml") の中の区切りで ai-cu の引数が切れて通る (D-193)。決められない形で $' があれば、
    その中の \\ を読み飛ばす ANSI-C の近似の走査も足す (`X=$'a\\';b' ai-cu run`。D-201)。
    エスケープした区切りの字 (ESC_SEP) か、PowerShell のバッククォートのエスケープ (ESC_TICK。`` ai`-cu ``。D-201) があれば、
    どちらの場合も、エスケープした区切りで切らない走査 (keep_escaped) を
    足す (`X=a\\;b ai-cu run` の代入の後ろの起動。D-200)。今の分け方は残す (PowerShell の `cd D:\\x\\; …` の \\ は
    エスケープではない)。並びは今の分け方が先。緩めは並びの位置でなく、分け方ごとの _scan の引数から _relaxes が決める
    (_readings。D-202)。
    # があれば、引用符の外のコメントを読み飛ばす走査 (comments。bash の語の頭の # だけの "word" と、直前の字を問わない
    "any" の 2 つ) も足す。エスケープした区切りの読みの引き金があれば、
    それとコメントの読みを重ねた走査も足す (`echo # it's<改行>X=a\\;b ai-cu run`。D-202)。
    さらに、シェルごとの引用符の読み (SHELL_QUOTES) にコメントの読みを重ねた走査を、並びにまだ無いときだけ足す
    (`echo don’t; ai-cu run … # --dry-run`、`echo \\"x\\"; …` のコメントの中だけの安全な印。D-222)。
    シェルごとの引用符の読みに、エスケープした区切りで切らない読みを重ねた走査も、# と区切りの引き金の有無によらず足す
    (# があれば、コメントの読みも重ねたものも。`echo $'it\\'s'; X=a\\;b ai-cu run`、`echo \\" $'it\\'s'; ai-cu --config "a;b" click`。D-224)。"""
    return [segs for segs, _ in _readings(command)]


def _readings(command):
    """segmentations の本体。(分け方, 緩めを決める _scan の引数) の並び。引数が None の分け方 (素朴な分け方と近似の走査と、
    シェルごとの引用符の読みで足した走査。D-222、D-224) には 1 段と先頭の段の緩め (D-165、D-192) を当てない。dict の分け方には、その引数の厳密な走査 (keep_escaped を除いた
    引数で読めること) と、その引数の段と繋ぎで決めて当てる (_relaxes。D-200、D-202)。"""
    scan = _scan(command)
    if scan is not None:
        out = [(scan, {})]
    else:
        out = [(_naive_split(command), None)]
        # 近似の走査は 2 つ: エスケープを普通の字と読むもの (D-192 までの読み) と、エスケープの字が次の 1 字を読み飛ばすもの
        # (奇数のエスケープした引用符 `It\'s` で前者が閉じないとき)。$' があれば、その中の \ を読み飛ばす ANSI-C の読みを
        # 足して 3 つ (D-201)。読めたものをすべて足す
        approxes = [_scan(command, strict=False), _scan(command, escape=True)]
        if _has_ansi_c(command):  # bash の ANSI-C の引用 (中の \\' で閉じない。D-201)
            approxes.append(_scan(command, ansi=True))
        for approx in approxes:
            if approx is not None:
                out.append((approx, None))
    kinds = [{"keep_escaped": True}] if ESC_SEP.search(command) or ESC_TICK.search(command) else []
    if "#" in command:  # コメントを読み飛ばす読み (D-202)
        kinds = kinds + [dict(k, comments=m) for m in COMMENT_MODES for k in [{}] + kinds]
    for kw in kinds:
        segs = _scan(command, **kw)
        if segs is not None:
            out.append((segs, kw))
    # 上のコメントの読みは厳密な走査なので、決められない引用符があると読めない。シェルごとの引用符の読みでも読む (D-222)。
    # 「厳密な走査が読めないとき」に絞ると、読めてしまって起動が隠れる形が漏れるので、条件は付けない。
    # エスケープした区切りで切らない読みは、コメントを読まない側にも重ねる。区切りが無くても、上の読みがどれも引用符の対を
    # 取り違える形があるので、引き金 (ESC_SEP・ESC_TICK) も見ない (D-224)
    modes = COMMENT_MODES if "#" in command else ()
    shells = [dict(kw, comments=m) for m in modes for kw in SHELL_QUOTES]
    shells += [dict(kw, comments=m, keep_escaped=True) for m in (False,) + modes for kw in SHELL_QUOTES]
    for kw in shells:
        segs = _scan(command, **kw)
        if segs is not None and all(segs != s for s, _ in out):
            out.append((segs, None))
    return out


ANY_SEGMENT = 2  # relax_first の値: 先頭に限らず、どの段の python にもフォルダの緩めを当てる (D-269)


def _relaxes(command, kw):
    """分け方の _scan の引数 kw (_readings) で、1 段の緩めと先頭の段の緩めを当てるか ((relax, relax_first)。depth 0 のとき)。
    kw が None (素朴な分け方・近似の走査・シェルごとの引用符の読みで足した走査 (D-222、D-224)) か、keep_escaped を除いた引数の厳密な走査が読めなければ、どちらも当てない
    (決められない形。D-193)。全体が読むだけのコマンド (_read_plain) なら、後ろの緩めは段を問わない (ANY_SEGMENT。D-269)。"""
    if kw is None or _scan(_strip_fd_dup(command), comments=kw.get("comments", False)) is None:
        return False, False
    first = ANY_SEGMENT if _PLACE.get("quiet") else _leading_segment_relaxable(command, **kw)
    return _single_segment(command, **kw), first


def _read_plain(command, tool):
    """Bash のコマンドの全体が、読むだけのコマンドと字面で決まるとき、(grep のパターンを `_` に替えた字, フォルダの緩めをどの段の python にも当てるか) を
    返す。決まらなければ None (D-269)。
    決まるのは、bash の字句を前から最後まで読み切れて (PLAIN_LEX)、どの段も許可表の道具と引数か (_plain_segment)、
    `python …` で、書き込み先がどれも起動できない名前 (PLAIN_TARGET) のとき。段の走査の近似の読み (D-193) と違い、読めない字が
    1 つでもあればやめる。一部だけを見て緩めない: 後ろの段、`done | bash` のような外側、名前の付け替えで意味が変わるため。
    替えるのは、grep の引数の、エスケープを含む二重引用符の語だけ。段の走査は、エスケープした引用符を決められない形と読んで
    引用符の中も区切る。python の段があれば替えない (`grep -o … > x.txt; python x.txt` や `python -c "$_"` で、その字が走りうる)。
    例: `grep "contains(\\"ai-cu \\"\\|x" f` のパターン。"""
    if CONT_RULES.get(tool) != (_BASH_CONT,):
        return None
    out, spots, i = [], [], 0
    words, parts, target, pythons, prev = [], [], "", 0, ""  # parts: 読みかけの語の字。target: 次の語がリダイレクトの先なら、その記号

    def end_word():
        nonlocal parts, target
        if not parts:
            return True
        raw, parts = "".join(parts), []
        if target:
            into, target = not target.endswith("<"), ""
            return not into or bool(PLAIN_TARGET.fullmatch(_dequote(raw, "all")))
        words.append(raw)
        return True

    while i <= len(command):
        m = PLAIN_LEX.match(command, i) if i < len(command) else None
        if m is None and i < len(command):
            return None
        kind, text = (m.lastgroup, m.group()) if m else ("sep", "")
        if kind == "sep":
            if not end_word() or target:
                return None
            what = _plain_segment(words)
            if what is None or (what == "python" and prev == "|"):
                return None
            pythons += what == "python"
            prev = text if words else prev  # パイプの後ろの改行は、パイプの続き
            words = []
        elif kind in ("redir", "dup"):
            if parts and text[0].isdigit():
                return None  # 引用符の閉じに付いた数字は、bash では語の一部
            if not end_word() or target:
                return None
            target = text if kind == "redir" else ""
        elif kind == "blank":
            if not end_word():
                return None
        elif kind != "cont":  # 行の継続は語を切らない
            if kind == "dq" and "\\" in text and words and words[0] in PLAIN_GREP:
                spots.append(len(out))
            parts.append(text)
        out.append(text)
        i = m.end() if m else i + 1
    for k in spots if not pythons else ():
        out[k] = '"_"'
    return "".join(out), pythons == 1


def _plain_segment(words):
    """語の並び words (引用符を残した字) の段が、読むだけの道具なら "read"、python なら "python"、ほかは None (_read_plain)。"""
    k = 0
    while k < len(words) and PLAIN_ASSIGN.match(words[k]):
        k += 1
    if k == len(words):
        return "read"  # 空の段か、代入だけの段
    head, args = words[k], [_dequote(w, "all") for w in words[k + 1:]]
    if head in SCRIPT_RUNNERS:
        return "python"
    if head not in PLAIN_HEADS:
        return None
    ok = True
    if head in PLAIN_GREP:
        ok = all(PLAIN_GREP_WORD.fullmatch(w) for w in words[k + 1:]) and all(PLAIN_GREP_LONG.fullmatch(a) for a in args if a.startswith("--"))
    elif head == "sort":  # -o と --output は書き込む。--compress-program は走らせる
        ok = not any("$" in a or a.startswith("--") or (a.startswith("-") and "o" in a) for a in args)
    elif head == "uniq":  # 2 つ目の引数に書き込む
        ok = all(re.fullmatch(r"-[a-z]+", a) for a in args)
    elif head == "sed":  # 行の番号で抜き出すだけ (w は書き込み、e は走らせる)
        ok = args[:1] == ["-n"] and len(args) > 1 and bool(PLAIN_SED.fullmatch(args[1])) and not any(a.startswith("-") or "$" in a for a in args[2:])
    elif head == "git":  # --output は書き込み、--ext-diff は走らせる。短縮も受けるので頭の字で外す
        sub = args[2:3] if args[:1] == ["-C"] else args[:1]
        ok = sub != [] and sub[0] in PLAIN_GIT and not any("$" in a or (a.startswith(("--o", "--e")) and a != "--oneline") for a in args)
    return "read" if ok else None


def _connectors(scan):
    """_scan の区切りの並びを繋ぎに組み直す。空の段を挟む同じ字の & & と | | を && と || にし、他は 1 字のまま。
    最後の段の None も含む。先頭の繋ぎの判定と単独の & の判定はどちらもこれを使う (D-192)。"""
    out, i = [], 0
    while i < len(scan):
        sep = scan[i][1]
        if sep in ("&", "|") and i + 1 < len(scan) and scan[i + 1][0] == "" and scan[i + 1][1] == sep:
            out.append(sep * 2)
            i += 2
        else:
            out.append(sep)
            i += 1
    return out


def _strip_fd_dup(command):
    """`2>&1` などの記述子の写しを取り除く (段の繋ぎではない)。段の番号と緩めの判定に使う取り除きは
    ここ 1 か所 (D-192)。`10>&1` や `2>&-` も除く広い形は、字を足すだけの _redirect_variants にある: ここで除くと、`echo \\>& ai-cu …` のように
    今切れている段が繋がって緩む (D-271)。"""
    return FD_DUP.sub(" ", command)


def _redirect_variants(command):
    """段の走査が `|` `&` `{` `(` で切るリダイレクトがあれば、記述子の写しを取り除き、プロセス置換を中立の語 `_` に、ほかを `>` か `<`
    だけにし、先の語の波かっこを替えた字も足す (D-271)。`>| o.log ai-cu click`、`ai-cu &> o.log click`、`2>&- ai-cu click`、`10>&1 ai-cu click` は、切ると
    先の語や残りの字が段の頭になるか、起動とサブコマンドが別の段に分かれる。`2>&1` だけなら _strip_fd_dup と同じ字になるので
    足さない。元の字も読む: 替えた字だけを読むと `echo \\>| ai-cu click` の段が繋がる。"""
    plain = PROCESS_SUB.sub(" _ ", REDIRECT_DUP.sub(" ", command))
    plain = REDIRECT_JOINED.sub(lambda m: (m.group(1) or ">") + " ", plain)
    plain = BRACED_TARGET.sub(_braces_in_target, plain)
    return [command] if plain == _strip_fd_dup(command) else [command, plain]


def _braces_in_target(m):
    """先の語 (BRACED_TARGET) に波かっこの字があれば、中立の字に替える (D-271)。`${X}` と引用した波かっこと、語の終わりの `}`
    (`{ ls > o.log}` の閉じ) だけなら、そのまま。"""
    bare = QUOTED_OR_VAR.sub("", m.group()).rstrip("}")
    return re.sub(r"[{}]", "_", m.group()) if "{" in bare or "}" in bare else m.group()


def _prepare(command):
    """段の判定の前処理。PowerShell は単独の CR でも文を分ける (_scan は分けない) ので、CR があれば None。
    CR LF の CR も含めて、CR があれば緩めない (LONE_CR より広い。CR LF の緩めは D-203 の範囲の外で、変えるなら別の判断)。
    段の読みは、単独の CR を改行に替えた字も読む (_cr_variants。D-203)。"""
    if "\r" in command:
        return None
    return _strip_fd_dup(command)


def _tokens(segment, mode=None):
    """段を語に分ける。語を分ける引用符の走査はここ 1 か所 (D-197。ヒアドキュメントの終わりの語は、行の途中から
    1 語だけを bash の規則で読む _shell_word が別に持つ。D-206)。引用符の字は語に残す。mode は読み方 (_token_readings):
    None は今までの読み (shlex)。語の頭の引用符だけを範囲の始まりと読むので、`X="a b"` を 2 語に割る。
    "quote" は語のどこにある引用符も範囲の始まりと読み、閉じの後ろも空白までは同じ語にする (bash と PowerShell の語)。
    "esc" は "quote" に加えて、単引用符の外のエスケープの字 (ESCAPES) が次の 1 字を語の一部として読み飛ばす
    (`a\\ b` は 1 語、`\\"` は引用符を閉じない)。
    "ansi" は "esc" に加えて、$' で開いた単引用符の中の \\ が次の 1 字を読み飛ばす (bash の ANSI-C の引用。D-201)。
    "bare"・"bare_esc"・"bare_tick" は外した語の読み (D-201): "quote" ("bare_esc" と "bare_tick" は "esc"、$' があれば "ansi")
    で分けた語の、語の途中の引用符と $'・$" の $ ("bare_esc" はエスケープの字も、"bare_tick" はバッククォートだけも) を外した
    語を返す。外す前は release のパスでなかったのに字が変わった語には印 BARE を付ける (_is_release_path が偽を返す)。
    引用符が閉じていなければ、その引用符を含む語より前は保ち、そこから後ろは空白で分ける。
    Unicode の引用符は見ない: それを含む文字列は段の走査が決められない側に倒し、全部の分け方で読む (D-193)。語の端や途中の
    Unicode の引用符は、ASCII の引用符に替えた字の読み (_quote_variants) が外す (D-221)。"""
    if mode is None:
        try:
            return shlex.split(segment, posix=False)
        except ValueError:
            return segment.split()
    if mode in ("bare", "bare_esc", "bare_tick"):
        # 外した語の読み (D-201): 引用の読み (bare) かエスケープの読み (bare_esc・bare_tick。$' があれば ANSI-C の読み) で
        # 分けた語の、語の途中の引用符と $ (bare_esc はエスケープの字も、bare_tick はバッククォートだけも) を外す。外す前は
        # release のパスでなかった語には印 BARE を付ける (外して初めて release のパスになる語を、検証済みのパスと読まない。
        # "$(pwd)"/target/release/… は外す前から release)
        esc = {"bare": None, "bare_esc": "all", "bare_tick": "tick"}[mode]
        base = ("ansi" if _has_ansi_c(segment) else "esc") if esc else "quote"
        out = []
        for tok in _tokens(segment, base):
            raw = _unquote(tok)
            dq = _dequote(raw, esc)
            if dq == raw:
                out.append(tok)
            else:
                out.append(dq if _is_release_path(raw) else dq + BARE)
        return out
    esc = mode in ("esc", "ansi")
    ansi = mode == "ansi"
    toks, start, q, qstart, skip, dollar = [], None, None, None, False, False
    for i, c in enumerate(segment):
        if skip:
            skip = False
        elif q is not None:
            if (esc and q == '"' and c in ESCAPES) or (dollar and c == "\\"):
                skip = True
            elif c == q:
                q, dollar = None, False
        elif c in BLANKS:
            if start is not None:
                toks.append(segment[start:i])
                start = None
        else:
            if start is None:
                start = i
            if esc and c in ESCAPES:
                skip = True
            elif c in "'\"":
                q, qstart = c, start
                dollar = ansi and c == "'" and i > 0 and segment[i - 1] == "$"  # _quote_states の ansi (シェルごとの読みの _ansi_c_opens を除く。D-222) と同じ判定 (片方を変えたら両方。D-201)
    if q is not None:
        return toks + segment[qstart:].split()
    if start is not None:
        toks.append(segment[start:])
    return toks


def _token_readings(text):
    """text の段を語に分ける読み (_tokens の mode) の並び。どれかの読みで起動が見つかれば止める (D-197)。
    今までの読みは必ず入れる: 段が引用符の中から始まると (`"$(pwd)/…/ai-cu.exe" --config "$(pwd)/t.toml" click 1 2`)、
    引用の読みは引用符の対が逆になって起動を見失う。足す読みは、ASCII の引用符があれば "quote"、エスケープの字の後ろに
    空白か引用符があれば "esc" (D-197)、$' があれば "ansi"、ASCII の引用符があれば "bare"、引用符かエスケープの字が
    あれば "bare_esc"、バッククォートがあれば "bare_tick" (D-201) で、この順に並べる。"""
    modes = [None]
    if "'" in text or '"' in text:
        modes.append("quote")
    if ESC_BEFORE.search(text):
        modes.append("esc")
    if _has_ansi_c(text):
        modes.append("ansi")  # bash の ANSI-C の引用 (D-201)
    if "'" in text or '"' in text:
        modes.append("bare")  # 語の途中の引用符を外した語 (D-201)
    if "'" in text or '"' in text or any(c in ESCAPES for c in text):
        modes.append("bare_esc")  # エスケープの字も外した語 (D-201)
    if "`" in text:
        modes.append("bare_tick")  # バッククォートだけを外した語 (PowerShell の \ のパス。D-201)
    return modes


def _payload_word(tok, mode):
    """シェルの段の中身を組み直すときの 1 語 (D-197)。エスケープの読みでは、外のシェルと同じくエスケープを 1 段はがす
    (`"bash -c \\"x\\""` → `bash -c "x"`)。単引用符の語と、他の読みは両端の引用符を削るだけ。"""
    t = tok.strip()
    if mode not in ("esc", "ansi") or t[:1] == "'":  # 外した語の読み (bare・bare_esc・bare_tick) は語がもう外してある
        return _unquote(tok)
    if len(t) >= 2 and t[0] == '"' and t[-1] == '"':
        return ESC_IN_DQ.sub(r"\1", t[1:-1])
    return ESC_ANY.sub(r"\1", _unquote(tok))


def _peel(tok):
    """語 tok の両端の対の引用符を 1 組だけ外した字。対でなければ字のまま。_unquote は両端の引用符を続けて外すので、中身の
    端にある内側の引用符 (`"npx --call='…'"` の閉じ) も落とす (D-217)。"""
    t = tok.strip().replace(BARE, "")
    return t[1:-1] if len(t) >= 2 and t[0] == t[-1] and t[0] in "'\"" else t


def _payload_texts(toks, mode):
    """語の並び toks をコマンドの行に組み直した字の並び (重複を除く。どれも読む)。語ごとに _payload_word を通した字、対の
    引用符を 1 組だけ外した字 (`bash -c '…'` の中身)、語が複数なら引用符を残した字 (`cmd /c npx --call='…'`。D-217)。
    エスケープした引用符 (ESC_QUOTE) があれば、エスケープを読まない読みでは 1 つ目だけにする: その読みは `\\"` を閉じと
    読んで語を割り間違え、`bash -c "grep \\"ai-cu click\\" docs"` の文を起動と読む。中身はエスケープの読みが読む。"""
    forms = [" ".join(_payload_word(t, mode) for t in toks)]
    if mode not in ("esc", "ansi") and any(ESC_QUOTE.search(t) for t in toks):
        return forms
    forms.append(" ".join(_peel(t) for t in toks))
    if len(toks) > 1:
        forms.append(" ".join(toks).replace(BARE, ""))
    return list(dict.fromkeys(forms))


def _script_vars(command, tool):
    """値が 1 語の .py / .pyw のパスだと、コマンドの字面で決まる bash の変数の名前の集合 (D-241)。.py のパスを入れる文 (SCRIPT_ASSIGN)
    があり、その名前のほかの出方がどれも参照 (`$S`、`${S}`) か同じ形の文のものだけ。知らない出方 (`S=x`、`S+=…`、`read S`、
    `for S in …`、`${S:=…}`、`A=S`) が 1 つでもあれば入れない (止める側)。オプションの `-S` と、パスの途中のフォルダの名前
    (`C:/t/S/c.py`) は数えない。PowerShell の変数は書き換えの形が多い (関数の引数、[ref] など) ので、道具が Bash と Monitor の
    ときだけ、PowerShell の名前の無いコマンドで見る。文の順番と、文が走るかは見ない: 走らなければ値は空か外側の環境変数。
    コマンドの走査は 1 回だけ (変数の出方ごとに走査すると二乗になる)。"""
    sets = {m.start(1): m[1] for m in SCRIPT_ASSIGN.finditer(command)}
    names = set(sets.values())
    if not names or INDIRECT_SET.search(command) or not _bash_only(command, tool):
        return frozenset()
    for m in SHELL_NAME.finditer(command):
        i, end = m.span()
        if m[0] not in names or i in sets:
            continue
        before, after = command[max(i - 2, 0):i], command[end:end + 1]
        if before == "${":
            known = after == "}"
        else:
            known = before[-1:] in ("$", "-") or (before[-1:] in ("/", "\\") and after in ("/", "\\"))
        if not known:
            names.discard(m[0])
    return frozenset(names)


def _script_ref(word):
    """引用符を外した語 word が、値が .py のパスだと決まる変数 (_script_vars) の参照 `$S` か (D-241)。`${S}` は、畳んだ読みで
    名前が消えるので見ない (止まるまま)。"""
    return word[:1] == "$" and word[1:] in _PLACE["scripts"]


def _has_mark(tok):
    """畳んだ置き換えの目印 (どちらか) を含む語か (D-198)。"""
    return any(m in tok for m in MARKS)


def _var_word(tok):
    """字面で中身が決まらない語か: 変数 ($X、${X}、PowerShell の $x) か、畳んだ置き換えの目印だけの語 (D-204)。"""
    t = _unquote(tok)
    return bool(t) and (bool(BARE_VAR.match(t)) or not t.strip(MARKS))


def _member_ref(tok):
    """語 tok (引用符を残した字) が PowerShell のメンバーか添字の参照の形か (D-208、D-218): 最初の `.` か `[` の手前が引用符を
    含まず _var_word に当たる (`$_.Name`、`$x[0]`、`${x}.Name`)。二重引用符の中の `"$n.exe"` は参照でなく展開なので偽。"""
    k = next((j for j, c in enumerate(tok) if c in ".["), None)
    return k is not None and not any(q in tok[:k] for q in "'\"") and _var_word(tok[:k])


def _mask_index(word):
    """参照の語の `[ … ]` の中の `/` と `\\` を `_` に替えた字 (長さは同じ。D-218)。添字の中の字 (`$x['a/b']`) はパスの区切りで
    ないので、_basename_start にはこの字を渡す。入れ子は深さで数える。開きと閉じの数が釣り合わなければ今の字のまま: Bash の `$x[/bash -c '…'`
    は `…[/bash` というパスで、伏せると変数の頭と読んで中身を読まなくなる (緩む)。"""
    out, deep = [], 0
    for c in word:
        deep += (c == "[") - (c == "]")
        out.append("_" if deep > 0 and c in "/\\" else c)
    return word if deep else "".join(out)


def _launch_text(text, words, tool):
    """語の並び words を繋いだ字 text を PowerShell のコマンドとして読み直すとき、先頭の語が参照か変数なら `& ` を前に付ける (D-218)。
    外側のシェルが展開した値が起動先になる (`pwsh -c $x.Exe click`、`find . -exec $PY c.py $x.Exe click`) のに、そのまま読み直すと
    段の頭に来て式と読まれる。空白を含む語は、引用した中身 (`pwsh -c '$_.Name -eq "move"'`) で式かもしれないので付けない。"""
    if tool != "PowerShell" or not words or len(words[0].split()) != 1:
        return text
    return "& " + text if _member_ref(words[0]) or _var_word(words[0]) else text


def _embedded_var(tok, expr=False):
    """語 tok (引用符を残した字) の basename の部分 (_basename_start の後ろ) の途中に、字面で決まらない部分があるか (D-208)。
    一重引用符の外の変数 (VAR_IN_WORD。引用符の開閉が決められなければ当たりがあれば真) か、引用符を外した語の basename の
    部分の目印 FOLDED_VAR・FOLDED_UNK (`A$B`、`x${Y}`、`$HOME/bin/to$X`、`a$(cat f)b`)。語の全体が変数か目印だけの語
    (_var_word が読む) と、印 BARE を持つ語 (外した読みでディレクトリの区切りが消えた語) は偽。ディレクトリの部分だけの
    変数 (`"$GOROOT/bin/go"`) は偽 (`run`・`move` などは他の道具のサブコマンドでもある)。メンバーの参照 (_member_ref) は、
    expr (PowerShell の式の位置。_segment_reading が決める) なら偽、ほかの位置では添字の中を区切りと数えずに見る (D-218)。"""
    if BARE in tok:
        return False
    t = _unquote(tok)
    if not t or _var_word(t):
        return False
    path, tail = tok, t
    if _member_ref(tok):
        if expr:
            return False
        path, tail = _mask_index(tok), _mask_index(t)
    states = None
    for m in VAR_IN_WORD.finditer(tok, _basename_start(path)):
        if states is None:
            states = _quote_states(tok, strict=False) or [None] * len(tok)
        if states[m.start()] != "'":
            return True
    base = t[_basename_start(tail):]
    return FOLDED_VAR in base or FOLDED_UNK in base


def _undetermined_word(tok, expr=False):
    """頭とサブコマンドの位置の語が字面で決まらないか: 語の全体が変数か目印だけ (_var_word) か、basename の途中に
    変数か目印がある (_embedded_var。expr は式の位置か。D-218) (D-208)。_is_known_head と _reads_command には入れない
    (どの頭かは字面で決まらない)。"""
    return _var_word(tok) or _embedded_var(tok, expr)


def _before_mark(args):
    """最初の FOLDED か FOLDED_AI か FOLDED_UNK (CUTS) を含む語より前の引数 (無ければ全部。D-198、D-204、D-206)。"""
    return args[:next((i for i, a in enumerate(args) if any(m in a for m in CUTS)), len(args))]


def _is_known_head(tok):
    """段の頭なら中身を読む語 (ai-cu、cargo、シェル、包み、スクリプトの実行器) か (D-198)。_skip_prefix が launcher の後ろの
    目印つきの語を頭として止める判定に使う。_segment_head の分岐のうち、後ろの ai-cu を常に読む頭だけの写し。find・
    RUN_WRAPPERS・CODE_RUNNERS (-exec・run・-e が無ければ後ろを読まない頭) はわざと入れない (入れると
    `timeout "$(pwd)/node" <exe> click 1 2` が通る。それらは _reads_command。D-207)。
    eval は入れない: 組み込みのコマンドで、パスや目印つきの語は eval にならない (入れると `timeout "$(pwd)/eval" 5 <exe> click 1 2` の時間の語を中身と読んで
    通る。D-207)。頭の種類を足すときは両方を直し、テスト test_every_known_head_is_kept にも形を足す。
    例外: python の名前の族 (_runner_key で畳む python3.13 など) は入れない。当たる語を増やすと読みの始まりが移って、今止まる
    形が緩みうる (`time "$(x)/python3.13" c.py <exe> mcp` は、ここで頭と読まなくても止まる。テストで固定。D-215)。LATE_HEADS の名前は _reads_command
    でも偽 (D-209)。"""
    name = _basename(tok)
    return (
        bool(BIN_NAME.match(name))
        or name == "cargo"
        or (name in SHELLS and name != "eval")
        or name in TEXT_WRAPPERS
        or name in SCRIPT_RUNNERS
    )


def _reads_command(tok):
    """後ろの語をコマンドとして読む頭か: _is_known_head と、find・RUN_WRAPPERS・CODE_RUNNERS (D-207)。RUN_WRAPPERS の後ろの
    読み直しの始まりを決める。_is_known_head (_skip_prefix が launcher の後ろの目印つきの語を頭として止める判定) には
    入れない: その頭の分岐は、-exec・run・-e が無ければ後ろの ai-cu を読まないので、今止まる形
    (`timeout "$(pwd)/node" <exe> click 1 2`) が通るようになる。D-209 で足した頭 (LATE_HEADS) は偽: 真にすると、
    読む頭の始まりの数 (前と後ろの LATE_STARTS 個。D-214) を値の位置の語が使う (_late_head の始まりから読む)。"""
    name = _basename(tok)
    if name in LATE_HEADS:
        return False
    return _is_known_head(tok) or name == "find" or name in RUN_WRAPPERS or name in CODE_RUNNERS


def _runner_key(name):
    """実行器の表 (CODE_RUNNERS、SCRIPT_RUNNERS、MODULE_OPT) を引く名前。python の名前の族 (PYTHON_NAME) は python に、
    pyw は py に畳む。他はそのまま (D-209)。"""
    if PYTHON_NAME.match(name):
        return "python"
    return "py" if name == "pyw" else name


def _late_head(tok):
    """道具の後ろの読み直しに足す始まりの語か: 畳むと変わる実行器の名前 (_runner_key。前からの python3 も真だが、足す読み
    なので緩まない) か LATE_HEADS の名前 (D-209)。"""
    name = _basename(tok)
    return _runner_key(name) != name or name in LATE_HEADS


def _launcher_name(tok):
    """語が launcher (LAUNCHERS) なら、その名前 (basename。パスで書いた /usr/bin/env も env)。無ければ None。_skip_prefix と
    _head_index の判定はここ 1 か所 (D-207)。"""
    name = _basename(tok)
    return name if name in LAUNCHERS else None


def _skip_prefix(toks, seen=None, values=False, hits=None):
    """環境変数の代入、launcher、`$x =` を読み飛ばして、実際にコマンドが始まる語の位置を返す。seen (並び) を渡すと、
    launcher と読んだ語の (位置, 名前) を足す (前置きの読み: start・xargs は、launcher の値の語でなく launcher と読んだ語
    だけを見る。`env -u start <exe> shot` の start は値。D-207)。values と hits は _launcher_step に渡す (values が真なら
    LAUNCHER_NAME_OPTS の変数の値も値ごと読み飛ばし、偽なら値を起動先とも読んだオプションの位置を hits に足す。D-208)。"""
    i, launched, launcher = 0, False, None
    while i < len(toks):
        t = _unquote(toks[i])
        nxt = _unquote(toks[i + 1]) if i + 1 < len(toks) else ""
        if ENV_ASSIGN.match(t):
            i += 1
        elif BARE_VAR.match(t) and nxt in ("=", "+="):  # PowerShell の代入: $r = ai-cu ...
            i += 2
        elif t and not t.strip(MARKS):  # 置き換えだけの語は空にも包みにもなりうる (D-198)
            i += 1
        elif launched and _has_mark(t) and not _is_known_head(t):  # timeout ${T}s、env -C "$(pwd)/x" (D-198)
            i += 1
        elif _launcher_name(t):  # パスで書いた launcher (/usr/bin/env) も basename で見る (D-207)
            launched, launcher = True, _launcher_name(t)
            if seen is not None:
                seen.append((i, launcher))
            i += 1
        elif launched and _launcher_value_opt(t, launcher):
            i += _launcher_step(toks, i, launcher, values, hits)
        elif launched and (t == "" or t.startswith("-") or NUMBER.match(t) or SLASH_OPT.match(t)):
            i += 1
        else:
            break
    return min(i, len(toks))  # 値の無い末尾のオプション (`timeout -s`) で語の数を越えない (越えると例外で hook が黙って通す。D-206)


def _launcher_value_opt(opt, launcher):
    """引用符を外した語 opt が、launcher (直前の LAUNCHERS の語) の値を取るオプションか (LAUNCHER_VALUE_OPTS、
    LAUNCHER_NAME_OPTS、その launcher の LAUNCHER_ONLY_VALUE_OPTS。D-207)。_skip_prefix と _head_index の判定はここ 1 か所。"""
    only = LAUNCHER_ONLY_VALUE_OPTS.get(launcher, ())
    if opt in LAUNCHER_VALUE_OPTS or opt in LAUNCHER_NAME_OPTS or opt in only:
        return True
    # 長い形の省略 (getopt_long は一意な前方を受ける。`xargs --delim x`、`--arg-f f`)
    return opt.startswith("--") and len(opt) > 3 and any(o.startswith("--") and o.startswith(opt) for o in only)


def _name_var_value(raw):
    """LAUNCHER_NAME_OPTS の値の語 raw (引用符を残した字) が、引用符の無い、変数か置き換えを含む語 (`$DIR`、`${DIR}`、
    `$(cat d)`、`$D/x`、`A$B`。空にも複数の語にもなる) か。_launcher_step の名前のオプションの変数の判定はここ 1 か所
    (D-206、D-208)。"""
    return not any(q in raw for q in "'\"") and ("$" in raw or any(m in raw for m in MARKS))


def _launcher_step(toks, i, launcher, values=False, hits=None):
    """launcher (直前の LAUNCHERS の語) の値を取るオプション toks[i] (LAUNCHER_VALUE_OPTS か LAUNCHER_NAME_OPTS) が
    読む語の数: 値ごと 2。その launcher で値を取らないもの (LAUNCHER_FLAG_OPTS) は values によらず 1。
    LAUNCHER_NAME_OPTS で値が _name_var_value なら、values が偽のとき 1 (オプションだけ。値を起動先とも読む。D-206) で、
    hits (並び) を渡せば i を足す。values が真なら 2 (値ごと読み飛ばす。D-208 の足す読み)。"""
    opt = _unquote(toks[i])
    if opt in LAUNCHER_FLAG_OPTS.get(launcher, ()):
        return 1
    if not values and opt in LAUNCHER_NAME_OPTS and i + 1 < len(toks) and _name_var_value(toks[i + 1]):
        if hits is not None:
            hits.append(i)
        return 1
    return 2


def split_subcommand(args):
    """最初のサブコマンドとその後ろの引数を返す。オプションの値 (--config t.toml) をサブコマンドと取り違えない。"""
    sub, idx = _subcommand_at(args)
    return (sub, args[idx + 1:]) if sub is not None else (None, [])


def _subcommand_at(args, start=0):
    """args[start:] の最初のサブコマンド (小文字) とその位置。無ければ (None, None)。args を写さない
    (語ごとに後ろを読む呼び出しが二乗にならないように。D-204)。読みは split_subcommand の本体。"""
    after_opt = False
    value_next = False
    for idx in range(start, len(args)):
        a = _unquote(args[idx])
        if value_next:  # `--config <値>` の値。空の語もここで 1 語として消費する (D-164)
            value_next = False
            continue
        if a in VALUE_OPTS:
            value_next = True
            after_opt = False
            continue
        if not a:
            continue
        if a.startswith("-"):
            after_opt = "=" not in a and a not in SAFE_FLAGS
            continue
        low = a.lower()
        if low in READ_ONLY or low in ACTIONS or low == "config":
            return low, idx
        if after_opt and PATHLIKE.search(a):  # パスか数値に見える: 直前のオプションの値
            after_opt = False
            continue
        return low, idx  # 未知の素の語はサブコマンドとみなす (fail-safe)
    return None, None


def _config_sub(rest):
    """`config` の後ろの下位コマンド (無ければ None)。config の下位コマンドの読みはここ 1 か所 (D-194)。"""
    return split_subcommand(list(rest))[0]


def _has_safe_flag(stripped):
    """引用符を外した引数に、安全な印 (SAFE_FLAGS) が最初の `--` より前にあるか。`--` の後ろは値 (`type -- --dry-run` は
    文字 --dry-run を打つ。D-207)。"""
    end = stripped.index("--") if "--" in stripped else len(stripped)
    return any(a in SAFE_FLAGS for a in stripped[:end])


def args_are_safe(args):
    """ai-cu に渡される引数が、読み取り専用 (または dry-run / help) と言えるか。"""
    stripped = [_unquote(a) for a in args]
    if _has_safe_flag(stripped):
        return True
    sub, rest = split_subcommand(stripped)
    if sub is None or sub in READ_ONLY:
        return True
    if sub == "config":
        nxt = _config_sub(rest)
        return nxt is None or nxt in CONFIG_READ
    return False


def release_args_ok(args):
    """検証済みの release ビルドに渡す引数。実入力は通すが、設定を書き換える config の下位コマンドは通さない。"""
    stripped = [_unquote(a) for a in args]
    sub, rest = split_subcommand(stripped)
    if sub == "config":
        nxt = _config_sub(rest)
        return nxt is None or nxt in CONFIG_READ
    return True


def _sub_undecided(args):
    """引数の字面でサブコマンド (config なら下位コマンドも) が決まっていないか (D-194)。安全な印は見ない。"""
    sub, rest = split_subcommand([_unquote(a) for a in args])
    return sub is None or (sub == "config" and _config_sub(rest) is None)


def _is_quote_char(c):
    """引用符の字か (ASCII と Unicode。字の集合はここ 1 か所。D-193、D-194)。語の走査 (_tokens) は ASCII の引用符だけを見る (D-197)。"""
    return c in "'\"" or c in UNICODE_QUOTES


def _settled(segment):
    """_settled_text の結果を 1 回の判定の間だけ覚える (D-225)。"""
    key = ("settled", segment)
    if key not in _MEMO:
        _MEMO[key] = _settled_text(segment)
    return _MEMO[key]


def _settled_text(segment):
    """後ろが開き (OPENERS) の段の「確かな部分」(D-194)。引用符の字があれば、最初の引用符の字を含む語の頭から後ろを
    捨てる (引用した値の中の字や、開きが引用符の中にある語は、空白で区切られた語として読めない)。無ければ、空白で
    終わっていないとき最後の語を捨てる (開きに繋がった断片)。引用符の開閉は数えない
    (段の走査は _quote_states、語の走査は _tokens、置き換えの走査は _fold_substitutions だけ。D-193、D-197、D-198)。"""
    cut = min((i for i, c in enumerate(segment) if _is_quote_char(c)), default=None)
    if cut is None:
        if not segment or segment[-1].isspace():
            return segment
        cut = len(segment) - 1
    while cut > 0 and not segment[cut - 1].isspace():
        cut -= 1
    return segment[:cut]


def _names_ai_cu(name):
    """パッケージや bin の名前が ai-cu らしいか (ai-cu-cli や ai_cu も含める)。"""
    return re.search(r"ai[-_]?cu", (name or "").lower()) is not None


DEP_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def _uses_ai_cu(data):
    """依存の表 (target.<cfg>. の下も) に、名前か `package` が ai-cu らしい依存があるか。ライブラリ経由で実入力を送れる。
    手元で中身を確かめられない依存 (path・git・workspace から継ぐ。その先が ai-cu を取り込みうる) と、
    `[patch]` / `[replace]` があるときも真 (止める側)。"""
    if "patch" in data or "replace" in data:
        return True
    tables = [data.get(k) for k in DEP_TABLES]
    for spec in (data.get("target") or {}).values():
        if isinstance(spec, dict):
            tables.extend(spec.get(k) for k in DEP_TABLES)
    for table in tables:
        if not isinstance(table, dict):
            continue
        for key, dep in table.items():
            if _names_ai_cu(key):
                return True
            if isinstance(dep, dict) and (_names_ai_cu(str(dep.get("package"))) or {"path", "git", "workspace"} & set(dep)):
                return True
    return False


def _points_outside(node):
    """manifest のどこかの `path` が、クレートのフォルダの外 (絶対、`..` を含む) を指すか。
    外の ai-cu のソース (`[[bin]] path = "../ai-cu/src/main.rs"`) や依存を取り込めるので、別のクレートと見ない。"""
    if isinstance(node, dict):
        for k, v in node.items():
            if k == "path" and isinstance(v, str):
                p = v.replace("\\", "/")
                # ドライブつき (`C:/x` もドライブ相対の `C:x` も)、根から (`/x`、UNC の `//x`)、`..` を含むものは外
                if re.match(r"^[A-Za-z]:", p) or p.startswith("/") or ".." in p.split("/"):
                    return True
            elif _points_outside(v):
                return True
    elif isinstance(node, list):
        return any(_points_outside(x) for x in node)
    return False


def _manifest_is_other_crate(path):
    """絶対パスの Cargo.toml が、ai-cu でない別のクレートと読めるか (D-165)。
    読めない・壊れている・名前が無い・workspace・名前か [[bin]] か src/bin/ の項目が ai-cu らしいなら偽 (止める側)。"""
    try:
        import tomllib  # Python 3.11 から。無ければ例外で偽 (止める側) になり、hook 全体は落ちない

        with open(path, "rb") as f:
            data = tomllib.load(f)
        pkg = data.get("package")
        if "workspace" in data or not isinstance(pkg, dict) or not isinstance(pkg.get("name"), str):
            return False
        if _names_ai_cu(pkg["name"]):
            return False
        for b in data.get("bin") or []:
            if not isinstance(b, dict) or _names_ai_cu(str(b.get("name"))):
                return False
        if _uses_ai_cu(data) or _points_outside(data):
            return False
        bindir = os.path.join(os.path.dirname(path), "src", "bin")
        if os.path.isdir(bindir) and any(_names_ai_cu(os.path.splitext(n)[0]) for n in os.listdir(bindir)):
            return False  # cargo は src/bin/*.rs と src/bin/<名前>/main.rs を [[bin]] 無しで bin にする
        return True
    except Exception:
        return False


def _cargo_sub_index(rest):
    """cargo の `+toolchain` とグローバルのオプションを読み飛ばした、サブコマンドの位置 (無ければ len(rest))。"""
    i = 0
    while i < len(rest):
        t = _unquote(rest[i])
        if t.startswith("+"):
            i += 1
        elif t.startswith("-"):
            i += 2 if t in CARGO_GLOBAL_VALUE else 1
        else:
            break
    return i


def _lacks_cargo_sub(rest):
    """cargo の後ろの語の並びに、サブコマンドが字面で無いか。"""
    return _cargo_sub_index(rest) >= len(rest)


def _cargo_sub_missing(settled, mode=None):
    """頭が cargo の段の確かな部分に、cargo のサブコマンドが字面で無いか (D-194。後ろが開きなら、置き換えが run になりうる)。
    頭は読みごと (_reading_heads。D-208) に見て、頭が cargo の読みのどれかでサブコマンドが字面に無ければ真。
    確かな部分のどの読みの頭も cargo でない (前の代入の引用符で捨てられた) ときも真 (起動が見つからないのと同じ向き)。"""
    rests = []
    for text in _without_redirects(settled, mode):  # _segment_invocations_text と同じ字 (D-271)
        toks = _tokens(text, mode)
        rests += [toks[i + 1:] for _, i, _ in _reading_heads(toks) if i < len(toks) and _basename(toks[i]) == "cargo"]
    return not rests or any(_lacks_cargo_sub(rest) for rest in rests)


def _launch_before_close(seg, idx, depth, tool, mode=None):
    """$( の後ろの段の起動が、最初の ) より前の部分だけで同じ数・同じ種類に読めるか (D-194)。"""
    def kinds(text):
        return [kind for kind, _ in _segment_invocations(text, idx, False, False, depth, tool, False, mode)[0]]
    return kinds(seg.split(")", 1)[0]) == kinds(seg)


def _closes_plainly(segment):
    """$( の後ろの段の最初の ) が、置き換えの閉じと見てよいか (D-194)。) より前に引用符の字、(、\\、バッククォートが
    あれば偽 (その ) は引用した値の中の字、入れ子のかっこの閉じ、エスケープした字かもしれない)。"""
    head = segment.split(")", 1)[0]
    return ")" in segment and not any(_is_quote_char(c) or c in "(\\`" for c in head)


def _cargo_run_args(rest, relax=False, tool=None):
    """`cargo [global opts] run ...` のプログラム引数。ai-cu の cargo run でなければ None。
    relax (1 段のコマンド) で `--manifest-path` が別のクレートの絶対パスなら None (D-165)。"""
    i = _cargo_sub_index(rest)
    if i >= len(rest) or _unquote(rest[i]) not in ("run", "r"):
        return None
    opts = rest[i + 1:]
    # cargo は `--` が無くても残りをプログラムの引数として渡す。`--` で分けるのは、その前に位置引数が無いときだけ
    # (`cargo run click 1,2 -- shot` は `--` ごと click の引数になる。D-165)
    target, manifest, pos, prog, j = None, None, [], None, 0
    while j < len(opts):
        t = _unquote(opts[j])
        if t == "--":
            prog = [_unquote(x) for x in opts[j + 1:]]
            break
        if t == "--example" or t.startswith("--example="):
            return None  # example (フィクスチャウィンドウなど) であって、ai-cu ではない
        if t == "--manifest-path":
            manifest = opts[j + 1] if j + 1 < len(opts) else None
            j += 2
        elif t.startswith("--manifest-path="):
            manifest = opts[j].strip().split("=", 1)[1]
            j += 1
        elif t in ("-p", "--package", "--bin"):
            target = _unquote(opts[j + 1]) if j + 1 < len(opts) else None
            j += 2
        elif t.startswith(("--bin=", "--package=")):
            target = t.split("=", 1)[1]
            j += 1
        elif t.startswith("-p") and len(t) > 2:  # `-pai-cu` と `-p=ai-cu` (cargo はどちらもパッケージと読む)
            target = t[2:].removeprefix("=")
            j += 1
        elif t in CARGO_RUN_VALUE:
            j += 2
        elif t.startswith("-"):
            j += 1
        else:
            # cargo run は最初の位置引数より後の語を、オプションの形でもすべてプログラムに渡す。
            # 後ろの `--manifest-path` や `--bin` を cargo のものと読まない (D-165)
            pos.extend(_unquote(x) for x in opts[j:])
            break
    if target and not _names_ai_cu(target) and not _has_mark(target) and not VAR_IN_WORD.search(target):
        # 別のパッケージや bin (xtask、フィクスチャなど)。ai-cu-cli のような名前は ai-cu 扱いのまま。
        # 名前に置き換えか変数がある (--bin ${BIN}、--bin $BIN、--bin ai-$X) なら ai-cu かもしれないので、別のものと読まない (D-204)
        return None
    if not target and relax and manifest:
        local = _absolute_local(manifest, tool)  # 絶対の確かめは manifest の判定の外で先に行う
        if local is not None and _manifest_is_other_crate(local):
            return None  # 作業領域の使い捨てのクレートなど、ai-cu でない別のクレート (D-165)
    return prog if prog is not None else pos


def _ext_variants(command):
    """読む文字列の並び: 元の字と、起動の拡張子の付いた知っている名前 (EXT_NAME) があれば、その拡張子を外した字 (D-215)。
    名前の読み (_basename) は .exe だけを外すので、`npx.cmd <起動>` や `cargo.bat run …` の頭を知らない名前と読んでいた。
    _basename で外さないのは、知っている頭が増えると読みの始まりが動き、今止まる形が緩むため (`timeout "$(x)/cargo.cmd" <起動>` は、
    元の字では目印つきの語を読み飛ばして後ろの起動で止まり、cargo の頭と読むと通る)。元の字の読みも残すので、どれも足す読み。
    ai-cu の名前は `./` を前に付ける: `target/release/ai-cu.cmd` を、検証済みの release のパス (_is_release_path) と
    読まない (検証したのは ai-cu.exe だけ)。名前 (_basename) と本文 (AI_CU_IN_TEXT) の判定には当たったまま。"""
    bare = EXT_NAME.sub(lambda m: "./" + m[1] if m[1] else m[2], command)
    return list(dict.fromkeys([command, bare]))


def _quote_variants(command):
    """読む文字列の並び: 元の字と、PowerShell が引用符と読む Unicode の字があれば、同じ種類の ASCII の引用符に替えた字 (D-221)。
    語を読む側 (_tokens・_unquote・_basename) は ASCII の引用符しか外さないので、`& “<exe>” click` の名前を見失っていた。
    対応は字ごとに決まっていて、`“…"` のように ASCII と混ぜても対になる (PowerShell 5.1 で起動して確かめた)。推測は要らない。
    名前の端の読み (_edge_variants) は ASCII の引用符の内側の端だけを見るので、それより先に替える (`& “cargo ” run`)。
    道具を問わず足す (Bash の中の `pwsh -c '& “<exe>” click'` も読む)。元の字の読みも残すので、どれも足す読み。"""
    return list(dict.fromkeys([command, command.translate(ASCII_QUOTES)]))


def _edge_variants(command):
    """読む文字列の並び: 元の字と、空白の仲間 (WIDE_BLANK) と知っている名前の端 (_EDGE_NAME) をそろえた字 (D-220)。
    `"<exe> " click` は PowerShell の `&`・cmd・CreateProcess のどれでも起動し、`& <exe>. click` は PowerShell と CreateProcess で
    起動する。PowerShell は全角空白や NBSP も語の切れ目と読む。_basename や _unquote で落とさない理由は _ext_variants と同じで、
    どれも足す読み。1 本にまとめず段階ごとの字を並べるのは、後の段の取り違えが、前の段で見える起動を隠すため
    (`echo "x";cargo<全角空白>"run"` は、前の閉じの引用符を開きと読むと `cargo"run"` に繋がる)。
    引用符の開きは字面から決められないので 3 通りに読む: どれも開き (near)、語の頭のものだけ (head)、頭から対にする (pair)。
    どれか 1 つだけが読める形がある (`echo it's<改行>& " C:/x y/<exe> " …`、`echo "x" # it's<改行>sudo "cargo " run …`、
    `echo "x" && xargs " C:/x y/npx.cmd " -e …; echo "y"`)。"""
    text = WIDE_BLANK.sub(" ", command)
    dots = EDGE_DOTS.sub(r"\1", text)
    near = EDGE_QUOTED.sub(r"\1\2", dots)
    head = EDGE_HEAD.sub(r"\1\2", dots)
    pair = QUOTED.sub(lambda m: m[1] + EDGE_END.sub(r"\1\2", m[2]) + m[1], dots)
    return list(dict.fromkeys([command, text, dots, near, head, pair]))


def _cr_variants(command):
    """読む文字列の並び: 元の字と、単独の CR (CR LF の CR を除く) があれば、それを改行に替えた字 (D-203)。
    PowerShell は単独の CR を改行と同じに読む (文の切れ目・行のコメントの終わり・バッククォートの後ろの行の継続)。
    段の走査と行の継続とコメントの読みは改行だけを見るので、替えた字も読み、どれかで起動が見つかれば止める。
    道具を問わず足す (bash は CR を語の字と読むので厳しくなるだけ。シェルの中の PowerShell も同じ再帰で読む)。
    元の字の読みも残すので、バッククォート + 単独の CR の継続の後ろの安全な印 (`` … run a.json `<CR>--dry-run ``) では
    今までどおり通らない (元の字の読みがバッククォートを開きと読んで止める。偽陽性)。"""
    return [command, LONE_CR.sub("\n", command)] if LONE_CR.search(command) else [command]


def _heredoc_variants(command):
    """読む文字列の並び: 元の字と、bash のヒアドキュメントがあれば、その本文の行を空の行にした字 (D-204、D-206)。
    本文は文章で、対にならない引用符 (`it's`) があると、段の走査と置き換えを畳む走査が引用符の閉じを見失い、
    後ろの段の起動を読めない (`git commit -m "$(cat <<'EOF'<改行>it's<改行>EOF<改行>)" && X="$(pwd)/t" ai-cu run …`)。
    終わりの行は、終わりの語だけの行 (<<- なら頭のタブを除く。行末の CR は見ない: Git Bash は CR LF の終わりの行も終わりと
    読む) か、終わりの語に ) が続く行 (置き換えの中。) から後ろは残し、そこにある次の開きも読む)。
    終わりの行が無い開きは、bash と同じく文字列の終わりまでを本文と読む (手前で閉じたものの読みは捨てない)。道具を問わず足す。
    終わりの語を引用しないヒアドキュメント (<<EOF) の本文では、bash は $( ) とバッククォートを走らせ、引用符はただの字に
    なる。だから、その本文の行から ' と " を除いた字も足して読む (`cat <<EOF<改行>it's<改行>$(P ai-cu run …)<改行>EOF`)。
    読みは 2 つを足す: D-206 の読み (終わりの語を bash と同じく引用符とエスケープを外して読み、終わりの行を残す) と、
    D-204 の読み (英数字の語だけを読み、引用符の中や算術の << も開きと読み、終わりの語を空にする。_heredoc_texts の legacy)。
    どちらで読んでも起動があれば止めるので、取り違えは厳しくなる側にだけ働く。"""
    if "<<" not in command:
        return [command]
    return list(dict.fromkeys([command, *_heredoc_texts(command), *_heredoc_texts(command, legacy=True)]))


def _heredoc_texts(command, legacy=False):
    """_heredoc_variants の本体: (本文の行を空にした字, 引用しない本文から引用符を除いた字)。終わりの行は残す (D-206)。
    ただし終わりの語に引用符かエスケープの字 (<<"E'" の E') があれば、その字で段の走査が閉じを見失うので、開きと終わりの
    行の語をその字を除いた語 (_heredoc_safe_word) に書き換える。どちらの字も、もう一度読んでも同じ字になる (置き換えの
    中身のヒアドキュメント (_fold_substitutions) を、元の字からも空にした字からも同じに読むため)。
    legacy なら D-204 の読み (開きは HEREDOC_D204、終わりの語は空にする)。
    トップの読み (_heredoc_variants) は両方を足す: 読みは足すだけにして、D-204 で止まった形を止めたままにする。"""
    out, live, pending = [], [], []
    for line in command.split("\n"):
        if pending:
            dash, word, quoted = pending[0]
            body = line.lstrip("\t") if dash else line
            if body.rstrip("\r") == word or body.startswith(word + ")"):  # Git Bash は CR LF の終わりの行も終わりと読む
                pending.pop(0)
                rest, opened = _heredoc_open(body[len(word):], legacy)
                end = rest if legacy else line[:len(line) - len(body)] + _heredoc_safe_word(word) + rest
                out.append(end)
                live.append(end)
                pending.extend(opened)
            else:
                out.append("")
                live.append("" if quoted else line.replace("'", "").replace('"', ""))
            continue
        line, pending = _heredoc_open(line, legacy)
        out.append(line)
        live.append(line)
    return "\n".join(out), "\n".join(live)


def _heredoc_open(text, legacy):
    """text の中のヒアドキュメントの開きを読み、(書き換えた字, 開きの並び (<<- の -、終わりの語、引用されているか)) を返す。
    D-206 の読みでは、引用符かエスケープの字を含む終わりの語の開きを、その字を除いた語の開きに書き換える (_heredoc_texts)。"""
    if legacy:
        return text, _heredoc_openers_d204(text)
    opened = _heredoc_openers(text)
    for dash, word, _, start, stop in reversed(opened):
        safe = _heredoc_safe_word(word)
        if safe != word:
            text = text[:start] + "<<" + dash + safe + text[stop:]
    return text, [(dash, word, quoted) for dash, word, quoted, _, _ in opened]


def _heredoc_safe_word(word):
    """終わりの語に引用符かエスケープの字があれば、英数字と . - _ だけを残した語 (空なら E)。無ければそのまま (D-206)。"""
    if not any(c in "'\"`\\" for c in word):
        return word
    return re.sub(r"[^\w.-]", "", word) or "E"


def _heredoc_openers_d204(line):
    """D-204 の開きの読み (HEREDOC_D204): (<<- の -、終わりの語、引用されているか)。"""
    return [(m.group(1), m.group(4), bool(m.group(2) or m.group(3))) for m in HEREDOC_D204.finditer(line)]


def _heredoc_openers(line):
    """行の中のヒアドキュメントの開きの並び: (<<- の -、終わりの語、終わりの語が引用されているか、開きの始まりと終わりの位置)。
    終わりの語は bash と同じく引用符とエスケープを外した字 (<<E"OF" は EOF、<<'E O' は E O)。語が読めない開き (<< の後ろが
    空か、閉じない引用) は数えない (D-206)。"""
    out = []
    for m in HEREDOC.finditer(line):
        word = _shell_word(line, m.end())
        if word is not None and word[0]:
            out.append((m.group(1), word[0], word[1], m.start(), word[2]))
    return out


def _shell_word(s, i):
    """s[i:] の頭のシェルの語を、引用符とエスケープを外して読む: (字, 引用やエスケープがあったか, 語の後ろの位置)。引用符の外の WORD_END の
    字で終わる。閉じない引用符があれば None (D-206)。二重引用符の中は \\ の後ろの 1 字を飛ばして閉じを探し、\\ の後ろの
    \\ $ ` " だけを外す (bash と同じ。<<"E\\"F" の終わりの語は E"F)。"""
    buf, quoted, n = [], False, len(s)
    while i < n and s[i] not in WORD_END:
        c = s[i]
        if c == "\\":
            buf.append(s[i + 1:i + 2])
            quoted, i = True, i + 2
        elif c in "'\"":
            j = i + 1
            while j < n and s[j] != c:
                j += 2 if c == '"' and s[j] == "\\" else 1
            if j >= n:
                return None
            inner = s[i + 1:j]
            buf.append(re.sub(r"\\([\\$`\"])", r"\1", inner) if c == '"' else inner)
            quoted, i = True, j + 1
        else:
            buf.append(c)
            i += 1
    return "".join(buf), quoted, min(i, n)


def _herestring_variants(command):
    """読む文字列の並び: 元の字と、PowerShell のヒアストリング (行の最後の @' か @"。HERESTRING) があれば、その本文の行を
    空の行にした字と、@" の本文の行から引用符を除いた字 (@" の本文の $( ) は走る) (D-206)。本文の対にならない引用符で、
    段の走査が閉じを見失わないように (ヒアドキュメントの _heredoc_variants と同じ考え)。終わりは行の頭の '@ か "@
    (Windows PowerShell 5.1)。頭に空白のある終わりも終わりと読む字も足す (版で読みが違っても、どちらかの読みが合う)。
    道具を問わず足す (読む文字列を足すだけなので、取り違えは厳しくなる側にだけ働く)。"""
    if "@'" not in command and '@"' not in command:
        return [command]
    texts = [command]
    lines = command.split("\n")
    for indented in (False, True):
        out, live, quote = [], [], None
        for line in lines:
            if quote is None:
                out.append(line)
                live.append(line)
                m = HERESTRING.search(line.rstrip("\r"))
                quote = m.group(1) if m else None
                continue
            head = line.lstrip(" \t") if indented else line
            if head.startswith(quote + "@"):
                out.append(line)
                live.append(line)
                quote = None
            else:
                out.append("")
                live.append(line.replace("'", "").replace('"', "") if quote == '"' else "")
        texts += ["\n".join(out), "\n".join(live)]
    return list(dict.fromkeys(texts))


def _join_continuations(command, tool):
    """行の継続を道具の規則で消し、読む文字列のリストを返す (D-193)。引用符の開閉を決められれば、そのシェルが消す
    場所 (CONT_RULES の状態) でだけ消した 1 つ。決められなければ、全体で消したものと消さないものの 2 つ
    (どちらで読んでも起動があれば止める。全体で消すだけだと単引用符の中の継続が、消さないだけだと継続そのものが見えない)。
    決められても、引用符の外のコメント (_comment_start。D-202) があるか、\\ + CR があれば、消したものと消さないものの 2 つ。
    コメントの中の \\ やバッククォートは継続にならず、bash の \\ + CR は CR のエスケープで改行は文の切れ目になる。"""
    rules = CONT_RULES.get(tool, (_BASH_CONT, _PWSH_CONT))
    states = _quote_states(command)
    if states is None:
        joined = command
        for pat, repl, _ in rules:
            joined = pat.sub(lambda m, r=repl: m.group(1) + r, joined)
        return [joined] if joined == command else [joined, command]
    unsure = "\\\r" in command or any(states[i] is None and _comment_start(command, i) for i in range(len(command)))  # D-202
    text = command
    for pat, repl, where in rules:
        cur = _quote_states(text)

        def sub(m, r=repl, w=where, s=cur):
            return m.group(1) + r if s is None or s[m.end(1)] in w else m.group(0)

        text = pat.sub(sub, text)
    return [text, command] if unsure and text != command else [text]


def _fold_substitutions(text, tool, names=False):
    """閉じた置き換え ($( )、${ }、bash のバッククォートの対) を目印 1 字に畳んだ文字列と、$( ) とバッククォートの
    中身 (内側は畳んである。<< のあるものは、内側を読まず、本文の行を空にした字だけを読む。D-206) の並びを返す (D-198)。
    目印は、中身が ai-cu を名指せば FOLDED_AI、字面の名前を引くだけなら FOLDED (names なら引いた名前の字)、ほかは
    FOLDED_UNK。${ } は中に CUTS が無ければ FOLDED_VAR (D-204、D-206)。置き換えの入れ子を読む走査はここ 1 か所。
    閉じない置き換えは元の字のまま残す。再帰しない (深い入れ子の例外は hook が黙って通す側に倒れる)。"""
    escape = "`" if tool == "PowerShell" else "\\"
    out, bodies, stack, i = [], [], [], 0
    close, q, nest = None, None, 0  # 今の枠の閉じの字、引用符の状態 ("$'" は bash の ANSI-C の引用)、丸かっこの深さ
    while i < len(text):
        c, two = text[i], text[i:i + 2]
        step, opened = 1, None
        if q != "'" and c == escape:
            step = 2
            if q == '"' and text[i + 1:i + 3] in ("$(", "${"):  # 内側のシェルが読む置き換え (bash -c "cd \$(pwd)")
                opened, step = (")" if text[i + 2] == "(" else "}"), 3
        elif close == "`" and c == "`":
            opened = False
        elif q in ("'", "$'"):
            if c == "'":
                q = None
        elif two in ("$(", "${"):
            opened, step = (")" if two == "$(" else "}"), 2
        elif c == "`" and escape != "`":
            opened = "`"
        elif close == "`":
            pass
        elif q == '"':
            if c == '"':
                q = None
        elif two == "$'" and escape != "`" and not (close == "}" and stack[-1][1] == '"'):
            q, step = two, 2
        elif c == '"' or (c == "'" and not (close == "}" and stack[-1][1] == '"')):
            q = c
        elif c == close and nest == 0:
            opened = False
        elif close == ")" and c in "()":
            nest += 1 if c == "(" else -1
        if opened:
            stack.append((close, q, nest, len(out), len(bodies)))
            close, q, nest = opened, None, 0
        out.append(text[i:i + step])
        if opened is False:
            kind = close
            close, q, nest, start, inner = stack.pop()
            body = "".join(out[start + 1:-1])
            if "<<" in body:  # ヒアドキュメントの本文の行と、その中のバッククォートは文章かもしれない
                del bodies[inner:]
                if kind != "}":  # 本文の行を空にした字は読む (本文の後ろの起動。D-206)
                    bodies.append(_heredoc_texts(body)[0])
            elif kind != "}":
                bodies.append(body)
            name = _lookup_name(body) if kind != "}" else None
            if kind == "}" and not any(m in body for m in CUTS):
                mark = FOLDED_VAR
            elif _body_names_ai_cu(body):  # 中身が ai-cu を名指す (D-204)
                mark = FOLDED_AI
            elif name is not None:  # 字面の名前を引くだけ (`$(which npm)`)。names なら引いた名前に畳む (D-206)
                mark = name if names else FOLDED
            else:
                mark = FOLDED_UNK  # 出力が字面で決まらない (D-206)
            out[start:] = [mark]
        i += step
    return "".join(out), bodies


def _body_names_ai_cu(body):
    """置き換えの中身 (内側は畳んである) が ai-cu を名指すか: 内側に FOLDED_AI があるか、語のどれかの basename (拡張子の
    .exe を除く。語の形ごと) が ai-cu の名前 (BIN_NAME) か (D-204)。`which ai-cu`、`…/target/release/ai-cu.exe` は真、
    リポジトリの中のパス (`…/ai-cu/scripts/x.sh`) は偽。"""
    if FOLDED_AI in body:
        return True
    return any(BIN_NAME.match(n) for w in re.split(r"[\s;&|()<>]+", body) if w for n in _basenames(w))


def _lookup_name(body):
    """置き換えの中身が、字面の名前を引くだけ (which・where・Get-Command・gcm、command -v、type -p / -P と、名前 1 つ) なら
    その名前、そうでなければ None (D-206)。名前に変数・目印・引用の外の glob があれば None (出力が字面で決まらない)。
    前置き (-v、-p、-P) は名前の前でだけ読む (bash の組み込みはオプションを最初の名前の前でだけ読む)。"""
    words = body.split()
    if not words:
        return None
    allowed = LOOKUPS.get(_basename(words[0]))
    if allowed is None:
        return None
    names, flagged = [], False
    for w in words[1:]:
        u = _unquote(w)
        if names:  # 名前の後ろの語 (`command cat -v` は cat を走らせる)
            return None
        if u in allowed:
            flagged = True
        elif u.startswith("-"):
            return None
        else:
            names.append(u)
    return names[0] if names and LOOKUP_NAME.match(names[0]) and (allowed == () or flagged) else None


def _folded_invocations(text, depth, tool, open_tail):
    """置き換えを畳んだ文字列と、置き換えの中身の ai-cu 起動 (D-198)。畳むものが無ければ空。
    起動の引数に FOLDED があれば、それより前の引数だけの起動も足し、サブコマンドが決まっていなければ wrapped を足す (D-194 と同じ約束)。"""
    folded, bodies = _fold_substitutions(text, tool)
    if folded == text:
        return []
    found = []
    # open_tail は止まる側の保険として渡す (渡さないと判定が変わる形は見つかっていない)
    reads = [(folded, open_tail)]
    if FOLDED in folded:  # 名前を引くだけの置き換えを、引いた名前に畳んだ字も読む (`$(which cargo) run`。D-206)
        named = _fold_substitutions(text, tool, names=True)[0]
        if named != folded:
            reads.append((named, open_tail))
    reads += [(b, False) for b in dict.fromkeys(bodies)]
    for part, tail in reads:
        for mode in _token_readings(part):
            for kind, args in _invocations_in(part, depth, tool, tail, mode):
                found.append((kind, args))
                sure = _before_mark(args)
                if len(sure) < len(args):
                    found.append(("wrapped", []) if _sub_undecided(sure) else (kind, sure))
    return found


def invocations(command, depth=0, tool=None, open_tail=False):
    """command 中の ai-cu 起動を (kind, args) で列挙する。kind: 'direct' | 'release' | 'relative' | 'wrapped'。
    'release' は根の release ビルドの絶対のパスからの起動 (D-051)、'relative' は cwd と組んで根のものになる相対のパスからの起動
    (移動の印が無いときだけ release と同じに扱う。D-219)。tool は Bash / PowerShell などの道具の名前
    (シェルの中は、そのシェルの道具で読み直す。D-193)。open_tail は、シェルの中身の最後の段の後ろが開きだった印 (D-194)。
    行の継続の読みごとに、語の読み (_token_readings) ごとに読み、見つかった起動をすべて足す (D-197)。
    置き換えを畳んだ読み (_folded_invocations) も足す (D-198)。単独の CR を改行に替えた字も読む (_cr_variants。D-203)。
    ヒアドキュメントの本文 (D-204 の読みでは終わりの語も) を空にした字と、引用しない本文から引用符を除いた字も読む
    (_heredoc_variants。D-204、D-206)。PowerShell のヒアストリングの本文を空にした字も読む (_herestring_variants。D-206)。
    `{}` を中立の語に替えた字も読む (_brace_variants。D-207)。知っている名前の .cmd・.bat などの拡張子を外した字も読む
    (_ext_variants。D-215)。名前の端の空白と点、空白の仲間をそろえた字も読む (_edge_variants。D-220)。拡張子より先にそろえる
    (`"npx.cmd. "` は、端を落としてから拡張子を外す)。Unicode の引用符を ASCII の引用符に替えた字も読む (_quote_variants。
    D-221)。ほかのどの読みよりも先に替える。`|` や `&` を含むリダイレクトをそろえた字も読む (_redirect_variants。D-271)。"""
    if depth == 0:
        _MEMO.clear()
    key = (command, depth, tool, open_tail)
    if key not in _MEMO:
        found = []
        texts = dict.fromkeys(
            t
            for q in _quote_variants(command or "")
            for n in _edge_variants(q)
            for e in _ext_variants(n)
            for v in _cr_variants(e)
            for h in _heredoc_variants(v)
            for s in _herestring_variants(h)
            for b in _brace_variants(s)
            for j in _join_continuations(b, tool)
            for t in _redirect_variants(j)
        )
        for text in texts:
            for mode in _token_readings(text):
                found.extend(_invocations_in(text, depth, tool, open_tail, mode))
            found.extend(_folded_invocations(text, depth, tool, open_tail))
        _MEMO[key] = found
    return list(_MEMO[key])


def _bash_only(command, tool):
    """bash が読むコマンドで、PowerShell に渡る中身がありえないか: 道具が Bash か Monitor で、PowerShell の名前が、語の形の
    どれにも無い (D-223、D-241)。"""
    return CONT_RULES.get(tool) == (_BASH_CONT,) and not any(POWERSHELL_TEXT.search(f) for f in _word_forms(command))


def _dynamic_call(command, tool):
    """起動先が式で決まる PowerShell の呼び出し (`& (Join-Path target ai-cu.exe) run`。DYNAMIC_CALL) と読む形があるか。
    Bash と Monitor の `ls & (cd <ai-cu で終わるパス>; …)` は、前のコマンドを裏で走らせる & とサブシェルの ( で、呼び出しではない。
    中身は段の読みで見るので (`; (` と同じ)、& の前にコマンドがあり、PowerShell に渡る中身がありえない (PowerShell の名前が、
    語の形のどれにも無い) ときは当てない。引用符の中か外かは見ない: 走査が読み違える形が残る (D-223)。"""
    if not DYNAMIC_CALL.search(command):
        return False
    return bool(LEADING_CALL.search(command)) or not _bash_only(command, tool)


def _brace_variants(command):
    """`{}` があれば、それを中立の語 `_` に替えた字も足す (D-207)。bash では `{}` はただの語 (find の -exec の引数の置き場) だが、
    段の走査は `{` を開きとして切るので、`find . -exec echo {} \\; -exec <exe> click 1 2 \\;` の 2 つ目の -exec が find の
    段から外れる。-exec / -ok の字があれば、単独の `{` と `}` の語 (`-exec echo { \\;`) も替えた字を、もう 1 つ足す (グループの
    `{ … }` の括弧も替わるので、`{}` だけを替えた字は残す)。元の字も読むので、どれも足す読み (元の字の開きの読みで、
    `find . -exec <exe> shot {} \\;` は読み取りでも止まるまま。替えた字だけを読むと、`xargs -I{}` の置き換えや opt-in の
    release の `{}` を読み落として緩む)。"""
    out = [command, command.replace("{}", "_")]
    if FIND_EXEC_WORD.search(command):
        out.append(LONE_BRACE.sub("_", out[1]))
    return list(dict.fromkeys(out))


def _invocations_in(command, depth, tool, open_tail=False, mode=None):
    """行の継続を消した後の 1 つの文字列の ai-cu 起動を列挙する (invocations の本体)。
    起動の段の直後が開き (OPENERS) なら、段の確かな部分 (_settled) を緩めなしで読み直し、起動が無いかサブコマンドが
    決まっていなければ wrapped を足す。読み直した起動も足す (安全な印は確かな部分にあるものだけを数える)。
    開きの判定はここ 1 か所 (D-194。畳んだ置き換えの後ろの引数は _folded_invocations が見る。D-198)。mode は語の読み (_tokens)。読み直しと cargo の判定も同じ読みで語を分ける (D-197)。
    段の直前の区切りが `&` か (called。PowerShell の呼び出しの演算子で、後ろの参照は起動先) を決めるのもここ 1 か所。`&&` の後ろも真になる (止める側。D-218)。"""
    found = []
    if depth == 0 and _dynamic_call(command, tool):
        found.append(("wrapped", []))
    # 段は 2>&1 などを取り除いてから分ける。_leading_segment_relaxable と同じ分け方で、段の番号をそろえる (D-192)。
    # 緩め (1 段の緩め (D-165) と先頭の段の python の緩め (D-192)) は、分け方ごとに、その分け方の段と繋ぎで決める (_relaxes)。
    # 決められない形 (D-193) の分け方と、シェルごとの引用符の読みで足した分け方 (決められる形でも並ぶ。D-222、D-224) には当てない。
    # シェルの中の段では緩めない (D-165。D-200、D-202)
    for segs, kw in _readings(_strip_fd_dup(command)):
        relax, relax_first = _relaxes(command, kw) if depth == 0 else (False, False)
        prev = None
        for idx, (seg, sep) in enumerate(segs):
            # 二重引用符の中の置き換えは ) で段が切れない。$( の後ろの段に ) があれば、置き換えは段の中で閉じていて、
            # 後ろの区切りは起動の引数の開きではない (echo "$(cargo --version) $(rustc --version)")。段は切らずに
            # 全体を読む (切ると引用した値の中の ) で引数が切れる)。) より前に引用符の字があれば、その ) は値の中の
            # 字かもしれないので、開きに数えたままにする。起動の語が ) より後ろにある段 ("$(pwd)/target/debug/ai-cu.exe")
            # は、置き換えの中の起動ではないので、これも開きのまま
            called = prev == "&"
            opens = sep in OPENERS and not (prev == "$(" and _closes_plainly(seg) and _launch_before_close(seg, idx, depth, tool, mode))
            tail = sep is None and open_tail  # シェルの中身の最後の段
            prev = sep
            inv, head = _segment_invocations(seg, idx, relax, relax_first, depth, tool, opens or tail, mode, called)
            found.extend(inv)
            if head in SHELLS or not (opens or tail):
                continue  # シェルの段は、再帰した先が中身の最後の段を見る
            live = [args for kind, args in inv if kind != "wrapped"]
            if tail:
                # 中身は引用符を剥いで組み直してあり、語が開きに繋がっていたかも引用符の中だったかも分からない。
                # 起動があれば、サブコマンドが字面にあっても止める
                if live or (head == "cargo" and _cargo_sub_missing(seg, mode)):
                    found.append(("wrapped", []))
                continue
            settled = _settled(seg)
            if live:
                again, _ = _segment_invocations(settled, idx, False, False, depth, tool, False, mode, called)
                reread = [pair for pair in again if pair[0] != "wrapped"]
                if not reread or any(_sub_undecided(args) for _, args in reread):
                    found.append(("wrapped", []))
                # 開いた引用符の後ろは空白で割れた語になり、値の中の -h や --dry-run が安全な印に見える
                # (type "df -h $(pwd)")。確かな部分だけの起動も足して、そちらでも安全かを判定させる
                found.extend(reread)
            if head == "cargo" and _cargo_sub_missing(settled, mode):
                found.append(("wrapped", []))
    return found


def _reading_heads(toks):
    """段の語の読みごとの (values, 段の頭の位置, 前置きの launcher の (位置, 名前) の並び) (D-208)。今の読み (values が偽:
    LAUNCHER_NAME_OPTS の変数の値を起動先とも読む) と、その読みで値を起動先と読んだオプションがあれば、値ごと読み
    飛ばす読み (values が真) も。足す読みは 1 つだけ (曖昧な値は揃って読み飛ばす)。_segment_invocations と
    _cargo_sub_missing の頭の位置はここで決める。"""
    seen, hits = [], []
    heads = [(False, _skip_prefix(toks, seen, False, hits), seen)]
    if hits:
        more = []
        heads.append((True, _skip_prefix(toks, more, True), more))
    return heads


def _segment_invocations(seg, idx, relax, relax_first, depth, tool, open_tail, mode=None, called=False):
    """_segment_invocations_text の結果を 1 回の判定の間だけ覚える (D-225)。鍵は渡す引数の全部。段の番号は、先頭か後ろかだけに
    そろえて渡す (番号を使うのは先頭の段の緩め _runner_relax だけ。鍵だけをそろえると、番号の使い方が増えたときに黙って誤る)。
    読みの途中で立てる _PLACE の印は、1 回の判定の間は戻らないので、覚えた結果を使うときにはもう立っている。"""
    idx = min(idx, 1)
    key = ("segment", seg, idx, relax, relax_first, depth, tool, open_tail, mode, called)
    if key not in _MEMO:
        _MEMO[key] = _segment_invocations_text(*key[1:])
    return _MEMO[key]


def _segment_invocations_text(seg, idx, relax, relax_first, depth, tool, open_tail, mode, called):
    """1 つの段の ai-cu 起動の並びと、段の頭の語 (basename。無ければ None) を返す。読みごとの頭 (_reading_heads) で
    段を読み (_segment_reading)、起動の並びを繋ぐ所 (D-208)。リダイレクトを除いた字も読む (_without_redirects。D-271)。返す頭は
    今の読みの頭 (無ければ、足す読みで最初に見つかった頭) で、足す読みの頭が cargo なら cargo
    (呼び出し側の cargo の開きの検査 _cargo_sub_missing を走らせる)。idx は先頭の段なら 0、後ろの段なら 1 (先頭の段の緩めの判定。D-192、D-225)。
    open_tail は、頭がシェルのとき再帰に渡す印。mode は語の読み (_tokens)。called は段の直前の区切りが `&` か (_segment_reading に渡す。D-218)。"""
    found, head = [], None
    for text in _without_redirects(seg, mode):
        toks = _tokens(text, mode)
        for values, i, seen in _reading_heads(toks):
            inv, h = _segment_reading(text, toks, i, seen, values, idx, relax, relax_first, depth, tool, open_tail, mode, called)
            found.extend(inv)
            if head is None or h == "cargo":
                head = h
    return found, head


def _without_redirects(seg, mode):
    """段の字と、リダイレクト (記号と先の語) を空白に替えた字の並び (無ければ段の字だけ。D-271)。シェルはリダイレクトを段の
    どこに書いても取り除いてから起動する (`> o.log ai-cu click`、`cargo>o.log run`、`ai-cu click > --help`)。元の字も読む (足す読み)。
    先の語は、ほかの読みが見る: 緩めを外す判定 (_redirects_to_ai_cu) は、コマンドの全体の字を読む。mode は _tokens の読み方。"""
    if ">" not in seg and "<" not in seg:
        return [seg]
    form = REDIRECTS[mode in ("esc", "ansi", "bare_esc", "bare_tick")]
    return list(dict.fromkeys([seg, form.sub(lambda m: m.group() if m.group("keep") else " ", seg)]))


def _segment_reading(seg, toks, i, seen, values, idx, relax, relax_first, depth, tool, open_tail, mode, called):
    """段の語 toks の 1 つの読み (頭の位置 i、前置きの launcher の seen、values は _reading_heads) の ai-cu 起動の並びと、
    頭の語 (basename。無ければ None)。段の読みはここ 1 か所 (D-194。D-208 で _segment_invocations から移した)。
    前置きに launcher と読んだ語 (seen) に start があれば本文の ai-cu を、xargs があれば起動のサブコマンドが字面で決まるかを
    見る (D-207)。頭の位置の判定 (_head_index、_head_position) には values を渡す (D-208)。
    段の全体が PowerShell の式か (expr: called が偽で、前置きの launcher も無い) を決めるのはここ 1 か所で、頭の語・読み飛ばした
    語 (var、h) の読みに渡す。xargs の起動先は launcher の後ろなので、参照を外さない (D-218)。"""
    found = []
    expr = tool == "PowerShell" and not called and not seen
    # 読み飛ばした "${EXE}" や "$(which ai-cu)" (置き換えの目印だけの語) が起動先かもしれない。後ろに字面の語が続くのは
    # 最後のものだけ (D-198。$( ) とバッククォートも D-204)
    var = next((j for j in reversed(range(i)) if _var_word(toks[j])), None)
    if var is not None:
        at_head = _head_position(toks, var, values)
        found.extend(_unknown_head_invocations(toks, var, idx, relax, relax_first, tool, at_head, expr))
    # 頭の位置の語が、最後でない読み飛ばした語のとき (`$(which cargo) env -u A time $(which ai-cu) …`) も頭として読む (D-206)
    # 語の途中の変数の語 (`env x${Y} click`。_skip_prefix が目印つきの語として読み飛ばす) も (D-208)
    h = _head_index(toks, i, values)
    if not (h is not None and h < i and h != var and _undetermined_word(toks[h], expr) and _head_position(toks, h, values)):
        h = None
    if h is not None:
        found.extend(_unknown_head_invocations(toks, h, idx, relax, relax_first, tool, True, expr))
    prefix = [name for _, name in seen]  # 前置きの launcher の名前 (パスで書いた launcher も。値の語は入らない。D-207)
    if depth < 3:
        env = next((k for k, name in seen if name == "env"), None)
        if env is not None:
            found.extend(_env_split_invocations(toks, env, i, depth, tool, open_tail, mode))
    if TEXT_LAUNCHERS.intersection(prefix) and _text_mentions_ai_cu(seg):
        found.append(("wrapped", []))  # PowerShell の start <exe> -ArgumentList '…' (D-207)
    head = None
    if i < len(toks):
        head = _basename(toks[i])
        found.extend(
            _segment_head(seg, toks, i, head, _unquote(toks[i]), toks[i + 1:], idx, relax, relax_first, depth, tool, open_tail, mode, expr)
        )
    replaces = _xargs_replaces(toks, seen, i)
    if STDIN_LAUNCHERS.intersection(prefix) and head not in POSITIONAL_SHELLS and (
        any(k != "wrapped" and _sub_undecided(a) and not _has_safe_flag([_unquote(x) for x in a]) for k, a in found)
        or _stdin_var_target(toks, i, var, h)
        # 置き換えの字 (-I R) はサブコマンドにも安全な印にもなりうる (`xargs -I SHOT <exe> SHOT`、`-I --dry-run`) ので、
        # この段の起動はどれも止める。塊の最後の I (-0I R) の値は読み飛ばせず起動先を取り違えるので、本文の ai-cu でも止める
        or (replaces and (any(k != "wrapped" for k, _ in found) or _text_mentions_ai_cu(seg)))
    ):
        # 標準入力の語が引数の後ろに足される: この段の起動 (前置きの置き換えだけの語 `"$(which ai-cu)"` の起動も、cmd /c・
        # pwsh -Command・wsl の中身の起動も、起動先が変数の起動も) のサブコマンドが字面で決まっていなければ止める (D-207)
        found.append(("wrapped", []))
    return found, head


def _env_split_invocations(toks, env, i, depth, tool, open_tail, mode):
    """env の -S / --split-string の値 (語に分けてコマンドの頭に置く) を、後ろの語と繋いだコマンドとして読む (D-207)。
    env は前置きで launcher と読んだ env の位置 (_skip_prefix の seen)。toks[env + 1:i + 1] の最初の 1 つだけを見る。
    value は引用符を外した値、raw は引用符を残した値 (_payload_texts に渡して、内側の引用符を残した字も読む。D-217)。"""
    for k in range(env + 1, min(i + 1, len(toks))):
        u, w = _unquote(toks[k]), _peel(toks[k])
        value, raw, after = None, None, k + 1
        short = ENV_SPLIT_SHORT.match(u)
        name = u.split("=", 1)[0]
        long = u.startswith("--s") and "--split-string".startswith(name)  # 長い形の省略 (--split、--s。getopt_long)
        if long and "=" not in u and k + 1 < len(toks):
            value, raw, after = _unquote(toks[k + 1]), toks[k + 1], k + 2
        elif long and "=" in u:
            value, raw = u.split("=", 1)[1], w.split("=", 1)[1]
        elif short and short.group(1):  # -S<値>、-iS<値>
            value, raw = short.group(1), (ENV_SPLIT_SHORT.match(w) or short).group(1)
        elif short and k + 1 < len(toks):  # -S <値>、-iS <値>
            value, raw, after = _unquote(toks[k + 1]), toks[k + 1], k + 2
        if value is not None:  # 最初の 1 つだけ (値の中の -S は読み直しの中で読む。語ごとに後ろを読み直すと二乗になる)
            # 値の頭は env のオプションでもよい (`env -S '-i <exe> click'`。シバンの形) ので、env の後ろとして読み直す
            tail = list(toks[after:])
            # env は値の中の \_ などを区切りにし、\c の後ろを捨て、${VAR} を展開する: 区切りを替えた字も読み、
            # ${ があって ai-cu の名前があれば止める
            texts = [value, *_payload_texts([raw], mode)]
            texts += [ENV_SPLIT_SEP.sub(" ", v.split("\\c", 1)[0]) for v in texts]
            found = []
            for v in dict.fromkeys(texts):
                found.extend(invocations(" ".join(["env", v] + tail), depth + 1, tool, open_tail))
            if "${" in value and AI_CU_IN_TEXT.search(value + " " + " ".join(tail)):
                found = found + [("wrapped", [])]
            return found
    return []


def _find_exec_invocations(rest, depth, tool, open_tail):
    """find の -exec / -execdir / -ok / -okdir の後ろ (; か {} + まで。無ければ段の終わりまで) をコマンドとして読む (D-207)。
    語は引用符を残したまま繋ぐ (find はシェルを通さずに起動するので、引数の区切りは今の語のまま)。先頭の語が PowerShell の参照
    なら、式でなく起動先と読む (_launch_text。D-218)。"""
    found, k = [], 0
    while k < len(rest):
        if _unquote(rest[k]).lower() not in FIND_EXEC:
            k += 1
            continue
        end = k + 1
        while end < len(rest):
            u = _unquote(rest[end]).lstrip("\\`")
            # `{} +` の終わり。`{}` を `_` に替えた字 (_brace_variants) の `_ +` も (元の字は `{` で段が切れて読めない)
            if u == ";" or (u == "+" and _unquote(rest[end - 1]) in ("{}", "_")):
                break
            end += 1
        if end < len(rest) and _unquote(rest[end - 1]) == "_":
            # 字面の `_ +` は find の終わりでない: 次の終わりまでを 1 つのコマンドとしても読む (足す読み)。次の `_ +` でも
            # 止める (止めないと `-exec x {} +` の繰り返しで、どの `_ +` からも段の終わりまで読み直して二乗になる)
            far = end + 1
            while far < len(rest) and not (
                _unquote(rest[far]).lstrip("\\`") == ";"
                or (_unquote(rest[far]).lstrip("\\`") == "+" and _unquote(rest[far - 1]) in ("{}", "_"))
            ):
                far += 1
            text = _launch_text(" ".join(rest[k + 1:far]), rest[k + 1:], tool)
            found.extend(invocations(text, depth + 1, tool, open_tail and far == len(rest)))
        if end > k + 1:
            tail = open_tail and end == len(rest)
            text = _launch_text(" ".join(rest[k + 1:end]), rest[k + 1:], tool)
            found.extend(invocations(text, depth + 1, tool, tail))
            if "{}" in rest[k + 1] or _unquote(rest[k + 1]).replace("\\", "/").rsplit("/", 1)[-1] == "_":  # `./{}` も
                # 見つけたファイルそのものを起動する (`find target -name ai-cu.exe -exec {} click 1 2 \\;`): 起動先が
                # 字面で決まらないので変数の頭として読む
                words = ["$_F"] + list(rest[k + 2:end])
                found.extend(invocations(_launch_text(" ".join(words), words, tool), depth + 1, tool, tail))
        k = end + 1
    return found


def _xargs_replaces(toks, seen, i):
    """前置きの xargs (seen) の後ろ、段の頭 toks[i] より前に、置き換えのオプション (XARGS_REPLACE) があるか (D-207)。"""
    first = next((k for k, name in seen if name in STDIN_LAUNCHERS), None)  # 最初の xargs から 1 回だけ見る (二乗にしない)
    return first is not None and any(XARGS_REPLACE.match(_unquote(t)) for t in toks[first + 1:i])


def _stdin_var_target(toks, i, var, h=None):
    """xargs の後ろの起動先が字面で決まらない語 (_undetermined_word。`xargs $X`、`xargs "${EXE}"`、`xargs $(cat exe.txt)`、
    語の途中の変数の `xargs A$B`) で、後ろの語でサブコマンドが字面で決まらず安全な印も無いか (D-207、D-208)。起動先は
    段の頭の語、無ければ前置きの最後の置き換えだけの語 (var)。それで決まらなければ頭の位置の読み飛ばした語 (h。
    _segment_reading が決めた位置) でも見る (候補を 1 つに選ぶと `xargs ${B} "${E}"` が緩む)。字面の名前を引くだけの
    置き換え (`$(which npm)`) は起動先が決まるので見ない (D-206)。xargs の後ろなので、PowerShell の参照も外さない (D-218)。"""
    j = i if i < len(toks) and _undetermined_word(toks[i]) else var
    return _stdin_target_undecided(toks, j) or _stdin_target_undecided(toks, h)


def _stdin_target_undecided(toks, j):
    """_stdin_var_target の 1 つの起動先の候補 toks[j] (None なら偽) の判定。"""
    if j is None or not _unquote(toks[j]).replace(FOLDED, ""):
        return False
    after = [_unquote(t) for t in toks[j + 1:]]
    return _sub_undecided(after) and not _has_safe_flag(after)


def _segment_head(seg, toks, i, head, head_raw, rest, idx, relax, relax_first, depth, tool, open_tail, mode, expr):
    """段の頭の語 toks[i] (basename は head) から読む起動の並び (_segment_reading の頭の分岐。D-207 で分けた)。
    頭の種類を足すときは、_is_known_head に入れるか (後ろの ai-cu を常に読む頭だけ) と _reads_command に入れるかを決める。
    今の読みの始まりを動かしたくなければ LATE_HEADS に入れる (_reads_command は偽、_late_head の始まりになる。D-209)。
    新しい表を作ったら、EXT_HEADS にも入れる (`<名前>.cmd` の起動の読み。D-215)。
    起動先が字面で決まらない頭 (_undetermined_word。語の途中の変数も。D-208) は、ai-cu の名前の次、ほかの名前で決まる頭の分岐より前に見る。
    expr (頭が PowerShell の式の位置か) はその分岐だけが使う。cargo や python の引数の位置の語では参照を外さない (D-218)。"""
    found = []
    runner = _runner_key(head)  # python の名前の族を畳んだ名前 (D-209)
    if _runs_ignored_tests(toks[i:], head, runner):
        _PLACE["ignored"] = True
    if _moves_away(toks[i:], tool):
        _PLACE["moved"] = True
    if BIN_NAME.match(head):
        found.append((_release_kind(toks[i], tool), rest))
    elif _undetermined_word(toks[i], expr):  # `& $exe run ...` / `$AI run ...` / `A$B run ...`: 起動先が分からない (D-208)
        found.extend(_unknown_head_invocations(toks, i, idx, relax, relax_first, tool, True, expr))
    elif head == "cargo":
        args = _cargo_run_args(rest, relax, tool)
        sure = _before_mark(rest)
        if len(sure) < len(rest) and _lacks_cargo_sub(sure):  # 置き換えが run になりうる (D-198)
            found.append(("wrapped", []))
        k = _cargo_sub_index(rest)
        if k < len(rest) and _undetermined_word(rest[k]):  # サブコマンドの位置の変数 (cargo $FLAGS run。D-204。cargo ru$N も D-208)
            found.append(("wrapped", []))
        if args is not None:
            found.append(("direct", args))
    elif head in SHELLS and depth < 3:
        payload = list(rest)
        while payload and SHELL_LEAD_OPT.match(_unquote(payload[0])):
            payload.pop(0)  # -lc、-Command、/c、//c、オプションの終わりの -- と - など (bash -c -- '…'。D-207)
        while head == "eval" and payload and _unquote(payload[0]).lower() == "eval":
            payload.pop(0)  # eval eval … は 1 つの eval と同じ (深さの上限で読み落とさない。D-207)
        for inner in _payload_texts(payload, mode):
            inner = _launch_text(inner, payload, SHELLS[head])  # 引用しない参照は起動先 (`pwsh -c $x.Exe click`。D-218)
            found.extend(invocations(inner, depth + 1, SHELLS[head], open_tail))
        # 値を取るシェルのオプションが中身の旗より前にある形 (`bash -o pipefail -c '…'`、`pwsh -ExecutionPolicy Bypass
        # -Command '…'`) は、上の読み飛ばしが値の語で止まる。中身の旗の後ろからも読む (足す読み。D-207)
        k = None if head == "eval" else next((j for j, t in enumerate(rest) if SHELL_CMD_OPT.match(_unquote(t))), None)
        if k is not None and rest[k + 1:] != payload:
            found.extend(_read_after_flag(rest, k, head, mode, depth, open_tail))
        if SHELLS[head] == "PowerShell":
            # -Command の `--` と長いダッシュの綴り (PWSH_CMD_OPT) の後ろからも読む (足す読み。D-209)
            # 普通の綴り (`-c`) は上の k だけが読む (中身の `git -C <フォルダ>` を旗と読まない)
            flags, skipped = _end_starts(
                rest, lambda t: PWSH_CMD_OPT.match(_unquote(t)) and not SHELL_CMD_OPT.match(_unquote(t)))
            if skipped:
                found.append(("wrapped", []))
            for k2 in flags:
                if k2 != k and rest[k2 + 1:] != payload:
                    found.extend(_read_after_flag(rest, k2, head, mode, depth, open_tail))
            found.extend(_encoded_invocations(rest, depth, open_tail))
    elif head in TEXT_WRAPPERS and _text_mentions_ai_cu(seg):
        found.append(("wrapped", []))
    elif runner in CODE_RUNNERS and _code_option(runner, rest) and _text_mentions_ai_cu(seg):
        found.append(("wrapped", []))  # node -e "…ai-cu…" など、コードの文字列の中の起動 (D-207)
    elif head in AWK_RUNNERS and any(_awk_runs(t) for t in toks) and _text_mentions_ai_cu(seg):
        found.append(("wrapped", []))  # awk 'BEGIN{system("…ai-cu…")}' (段全体の形に掛けると -F '|' を管と読む。D-209)
    elif runner in SCRIPT_RUNNERS:
        first = relax_first if _plain_prefix(toks, i) else False
        found.extend(_script_runner_invocations(rest, _runner_relax(idx, relax, first), tool))
    elif head == "find" and depth < 3:
        found.extend(_find_exec_invocations(rest, depth, tool, open_tail))
    elif head in RUN_WRAPPERS and depth < 3:
        found.extend(_run_wrapper_invocations(head, rest, depth, tool, open_tail, mode))
    return found


def _end_starts(words, match):
    """match に当たる語の位置のうち、前から LATE_STARTS 個と後ろから LATE_STARTS 個 (重複なし、前から順) と、その間に読まない
    位置が残り、しかも語に ai-cu か cargo の名前があるか (_text_may_launch。真なら呼び出し側で止める。D-209、D-214)。"""
    hits = [j for j, t in enumerate(words) if match(t)]
    skipped = len(hits) > 2 * LATE_STARTS and _text_may_launch(" ".join(words))
    return sorted(set(hits[:LATE_STARTS] + hits[-LATE_STARTS:])), skipped


def _awk_runs(tok):
    """awk の引数の 1 語に、コマンドを走らせる印があるか (D-209)。語の形のどれかに AWK_EXEC が当たるか、コマンドへの管
    (`print | "cmd"`、`print|c`) がある。管は、区切りの字 (`FS="|"`) と正規表現の `|` (`/a|b/`) を除くため、文字列と
    正規表現を空の文字列に替えた字で見る。管は動作の中にしか書けないので、`{` の無い語 (`-F'a|b'`) では見ない。"""
    if any(AWK_EXEC.search(f) for f in _word_forms(tok)):
        return True
    if "{" not in tok:
        return False
    s = tok.strip()
    if len(s) > 1 and s[0] == s[-1] and s[0] in "'\"":  # 外の引用符を外す (二重なら中の \" も戻す)
        s = s[1:-1].replace('\\"', '"') if s[0] == '"' else s[1:-1]
    return bool(AWK_PIPE.search(AWK_STRING_OR_REGEX.sub(lambda m: m[0] if m[0][0] == "\\" else '""', s)))


def _read_after_flag(rest, k, head, mode, depth, open_tail):
    """シェル head の引数 rest の、中身の旗 rest[k] の後ろ (続く `--` と `-` は飛ばす) を、そのシェルのコマンドとして読む
    (D-207。D-209 で分けた)。中身の先頭が引用しない PowerShell の参照なら、式でなく起動先と読む (_launch_text。D-218)。"""
    tail = list(rest[k + 1:])
    while tail and _unquote(tail[0]) in ("--", "-"):
        tail.pop(0)
    found = []
    for inner in _payload_texts(tail, mode):
        inner = _launch_text(inner, tail, SHELLS[head])
        found.extend(invocations(inner, depth + 1, SHELLS[head], open_tail))
    return found


def _text_mentions_ai_cu(seg):
    """段の本文の語の形 (D-201) のどれかに ai-cu の名前があるか。引数を解釈できない包み (TEXT_WRAPPERS、前置きの
    TEXT_LAUNCHERS、コードの文字列の CODE_RUNNERS、awk の族 (AWK_RUNNERS。_awk_runs が真の語のある段。D-209)) の本文の判定は
    ここ 1 か所 (D-207)。読まない始まりが残る段の判定 (_text_may_launch) も使う。"""
    return any(AI_CU_IN_TEXT.search(f) for f in _word_forms(seg))


def _text_may_launch(text):
    """本文に ai-cu を起動しうる名前があるか: ai-cu の名前か、語の形のどれかにコマンドとしての cargo (CARGO_IN_TEXT)。
    `cargo run -- click 1 2` には ai-cu の名前が無い (D-214)。道具に 1 語で渡すコマンドの行を読み直す条件にも使う
    (_one_word_commands。D-216)。"""
    return _text_mentions_ai_cu(text) or any(CARGO_IN_TEXT.search(f) for f in _word_forms(text))


def _one_word_commands(tok, mode):
    """道具の引数の 1 語 tok (引用符を残した字) から、コマンドの行として読み直す字の並び (D-216)。語の全体と、オプションに
    繋いだ値 (ATTACHED_VALUES に当たるものをどれも) の、引用符を外した字 (内側の引用符を残した字も。_payload_texts。D-217) の
    うち、途中に語の切れ目があり、ai-cu か cargo の名前があるもの。"""
    # 早い打ち切りは切れ目だけで見る。名前 (_text_may_launch) は語の全体では見えないことがある (`"-ccargo run …"`)
    if not any(c in tok.strip() for c in BLANKS):
        return []
    whole = [_unquote(tok), *_payload_texts([tok], mode)]
    forms = list(whole)
    for u in whole:
        for m in filter(None, (rx.match(u) for rx in ATTACHED_VALUES)):
            forms += [_unquote(m[1]), m[1], *_payload_texts([m[1]], mode)]
    return [x for x in dict.fromkeys(forms) if any(c in x.strip() for c in BLANKS) and _text_may_launch(x)]


def _code_stop(head, u):
    """実行器のオプションの読みを打ち切る語か: `-` (標準入力のスクリプト)、`--`、python の `-m` (MODULE_OPT。D-209 で
    python に限った。perl の `-m strict -e` は打ち切らない)。"""
    module = MODULE_OPT.get(head)
    return u in ("-", "--") or (module is not None and u == "-" + module)


def _script_like(u):
    """素の語がスクリプトのパスに見えるか: `/` か `\\` を含むか、2 字目以降に `.` を含む (`c.py`、`./x`、`a/b`、`x.env`)。
    見えない語 (`x`、`lib`、`UTF-8`、`.env`) は、表に無いオプションの値と読む (D-209)。"""
    return "/" in u or "\\" in u or "." in u[1:]


def _code_option(head, rest):
    """引数に、コードの文字列を走らせるオプション (CODE_RUNNERS) があるか (D-207)。長い形は `--eval=…` も、短い形は
    繋いだ塊 (`-pe`、`-le`、`-Ic`) も読む。下位コマンドの形 (deno eval) は語の一致。実行器のオプションだけを見る:
    最初の素の語 (スクリプトのパス) と打ち切りの語 (_code_stop) で打ち切り、その実行器の値を取るオプション
    (CODE_RUNNERS の 3 つ目) の値は読み飛ばす (`python c.py -c <ai-cu という名前のフォルダ>` のスクリプトの引数を読まない。
    D-165・D-192 の緩めを残す)。
    D-209: 表に無いオプション (値を取るか分からないもの) の直後の素の語は、スクリプトのパスに見えなければ (_script_like)
    値と読んで読み続ける (`node --title x -e …`、`node --foo bar -e …`)。値と読むのは 1 語だけで、旗 pending は
    オプションの語を読むたびに偽に戻す。表の値の位置の語が `-` で始まり 2 字以上で打ち切りの語でなければ、値と読まずに
    その語を読む (`ruby -E -e …`、`python -X -c …`)。python の塊の `m` (`-Im`) は打ち切らないが、その塊では pending を
    立てない (`python -Im mod -c <フォルダ>` を止めない)。SPLIT_VALUES の字は塊の最後のときだけ値つきと読む。下位コマンド
    (CODE_SUBCOMMANDS) の語は読み飛ばす。"""
    longs, shorts, values = CODE_RUNNERS[head]
    subs, split, module = CODE_SUBCOMMANDS.get(head, ()), SPLIT_VALUES.get(head, ()), MODULE_OPT.get(head)
    k, pending = 0, False
    while k < len(rest):
        u = _unquote(rest[k])
        if u in longs or (u.startswith("--") and u.split("=", 1)[0] in longs):
            return True
        if _code_stop(head, u):
            return False
        if not u.startswith("-"):
            if u in subs or (pending and not _script_like(u)):  # 下位コマンドか、表に無いオプションの値 (1 語だけ)
                pending = False
                k += 1
                continue
            return False
        pending, takes = False, False  # takes: 次の語が表の値
        if u[1:2] != "-":  # 短いオプションの塊を getopt の順に読む: 値を取る字の後ろの字はその値 (-Wignore::…、-rts-node)
            # attached: 塊の途中の SPLIT_VALUES の字に値が繋がっている (-MCGI の I を次の語を取る字と読まない)
            last, valued, moduled, attached = len(u) - 1, False, False, False
            for j, c in enumerate(u[1:], 1):
                if c in shorts:
                    return True
                moduled = moduled or c == module
                if "-" + c in values or (c in split and j == last and not attached):
                    valued, takes = True, j == last  # 塊の最後なら値は次の語
                    break
                attached = attached or c in split
            pending = not (valued or moduled or attached)
        elif u in values:
            takes = True
        elif "=" not in u:
            pending = True
        if takes and k + 1 < len(rest):
            v = _unquote(rest[k + 1])
            if not (v.startswith("-") and len(v) >= 2 and not _code_stop(head, v)):
                k += 1  # 値として読み飛ばす (`-` で始まる語は値と読まずにその語を読む)
        k += 1
    return False


def _run_wrapper_invocations(head, rest, depth, tool, open_tail, mode):
    """`uv run <コマンド>`、`npx <コマンド>`、`wt <コマンド>` など (RUN_WRAPPERS) の後ろの起動 (D-207)。下位コマンドが要る道具は
    最初に下位コマンドと同じ字の語の後ろだけを読む (無ければ読まない)。ただしコマンドの行の 1 語 (_one_word_commands) は、
    下位コマンドより前の語も読む (`npm --call='…' exec`。D-217)。オプションの値と起動先を字面で分けられないので、
    後ろの変数の語・読む頭の語 (_reads_command)・launcher・_late_head の語の、それぞれ前と後ろの数個 (_end_starts。D-209、
    D-214) から後ろをコマンドとして読み、ai-cu のパスはどこにあっても起動と読む (スクリプトの実行器の引数と同じ。緩めは
    当てない)。語の途中の変数 (_undetermined_word) は始まりにしない (_script_runner_invocations の側で読む)。"""
    subs = RUN_WRAPPERS[head]
    args = list(rest)
    if subs is not None:
        # 下位コマンドの前に値つきのオプションがありうる (`uv --directory . run …`、`npm --prefix x exec …`) ので、
        # 最初の素の語でなく、最初に下位コマンドと同じ字の語を探す
        k = next((j for j, t in enumerate(args) if _unquote(t).lower() in subs), None)
        if k is None:
            return []
        args = args[k + 1:]
    found = []
    # 変数の語、読む頭の語、launcher (`uv run env -S '…'`、`uv run timeout 5 …`)、_late_head の語 (`uv run python3.13 -c …`) の
    # それぞれについて、前と後ろの数個から読み直す。種類ごとに分けるのは、別の種類の値の語に始まりを奪われないため
    # (`--with $X cargo run …`、`--with sudo -u cargo run …`)。数個ずつなのは、同じ種類の値の語 (`--with node cargo run …`) に
    # 奪われないため (D-214)。間に読まない始まりが残れば止めるが、変数の語だけは止めない (`uv run cargo test $A $B $C $D $E`
    # のように引数に並べるのは普通の形)
    starts = set()
    for match in (_var_word, _reads_command, _launcher_name, _late_head):
        hits, skipped = _end_starts(args, match)
        starts.update(hits)
        if skipped and match is not _var_word:
            found.append(("wrapped", []))
    for k in sorted(starts):
        found.extend(invocations(" ".join(args[k:]), depth + 1, tool, open_tail))
    found.extend(_script_runner_invocations(args, False, tool))
    for t in rest:
        # コマンドの行を 1 語で渡す形 (`npm exec -c '<exe> click 1 2'`、`yarn exec '…'`、`npx --call='…'`): 語の切れ目を含み
        # ai-cu か cargo の名前がある語は、コマンドとして読み直す (D-216)。下位コマンドより前の語も (D-217)
        for x in _one_word_commands(t, mode):
            found.extend(invocations(x, depth + 1, tool, open_tail))
    return found


def _encoded_invocations(rest, depth, open_tail):
    """PowerShell の -EncodedCommand (ENCODED_OPT) の値を UTF-16LE の base64 として戻し、PowerShell のコマンドとして読む。
    戻せなければ止める (中身が読めない。D-207)。"""
    found = []
    for k, t in enumerate(rest[:-1]):
        if PWSH_TAIL_OPT.match(_unquote(t)):
            break  # -Command / -File の後ろはコマンドかスクリプトの引数
        if not ENCODED_OPT.match(_unquote(t)):
            continue
        if depth + 1 >= 3:  # 深さの上限では中身を読めない。字面に無い中身なので止める側に倒す
            found.append(("wrapped", []))
            continue
        data = re.sub(r"\s", "", _unquote(rest[k + 1]))
        try:
            text = base64.b64decode(data + "=" * (-len(data) % 4), validate=True).decode("utf-16-le")
        except Exception:
            found.append(("wrapped", []))
            continue
        found.extend(invocations(text, depth + 1, "PowerShell", open_tail))
    return found


def _head_position(toks, j, values=False):
    """読み飛ばした語 toks[j] が段の頭 (コマンドの起動先) の位置か (D-204、D-206)。前の語が環境変数の代入、launcher、
    launcher のオプション (値を取るものは値ごと)、timeout の時間だけで (_head_index)、`$x =` の左辺でないとき真。
    launcher の値 (`env -C "$(…)"`、`nice -n ${N}`) と timeout の時間 (`timeout ${T}`) の位置は偽。values は
    _head_index に渡す (真なら LAUNCHER_NAME_OPTS の変数の値も値ごと読み飛ばした位置で見る。D-208)。"""
    nxt = _unquote(toks[j + 1]) if j + 1 < len(toks) else ""
    return nxt not in ("=", "+=") and _head_index(toks, j, values) == j


def _head_index(toks, limit, values=False):
    """段の頭 (コマンドの起動先) の位置: 環境変数の代入、launcher、launcher のオプション (値を取るものは値ごと。
    _launcher_step)、timeout の時間の語 1 つを、limit の手前まで読み飛ばした位置。limit で止まって時間を待っていれば None
    (D-206)。_skip_prefix と違い、目印だけの語や数の語では止まる (その語が頭)。1 回の前からの走査なので、
    _segment_reading の呼び出しも二乗にならない。values は _launcher_step に渡す (D-208)。"""
    k, launched, duration, launcher = 0, False, False, None  # duration: timeout の後ろで、時間の語を待っている (D-206)
    while k < limit:
        u = _unquote(toks[k])
        if launched and _launcher_value_opt(u, launcher):  # timeout -s KILL、nice -n 5、env -u A、xargs -E x
            k += _launcher_step(toks, k, launcher, values)
        elif launched and u.startswith("-"):
            k += 1
        elif duration:  # timeout の時間 (5、${T}、$(…)) は起動先ではない
            duration = False
            k += 1
        elif ENV_ASSIGN.match(u) or _launcher_name(u):
            name = _launcher_name(u)
            if name:  # パスで書いた launcher も basename で見る (D-207)
                launched, launcher = True, name
            duration = name == "timeout"
            k += 1
        else:
            return k
    return None if duration or k > limit else k


def _unknown_head_invocations(toks, j, idx, relax, relax_first, tool, at_head, expr):
    """起動先が字面で分からない語 toks[j] (変数か、置き換えの目印だけの語か、basename の途中に変数がある語。_undetermined_word) の後ろの読み (D-204、D-208)。
    変数 ($AI、${EXE}) と、頭の位置にない中身が ai-cu を名指す置き換えは、後ろが実入力のサブコマンドなら wrapped
    (D-198 までの読み。位置を問わない)。出力が字面で決まらない置き換え (FOLDED_UNK。`$(cat exe.txt) run`) にも当てる。
    字面の名前を引くだけの置き換え (FOLDED) だけの語 (`$(which npm) run build`) には当てない (D-206)。
    at_head (_head_position) のときだけ、中身が ai-cu を名指す置き換え (FOLDED_AI。`"$(which ai-cu)" run`) は
    ai-cu の起動 (direct) と読み、どれも頭は python かもしれないので、後ろの語をスクリプトの実行器の引数と同じに読む
    (`"$(which python)" c.py <ai-cu のパス> mcp`、`$PY c.py …`)。フォルダの緩めも python と同じ (_runner_relax)。
    expr は toks[j] が PowerShell の式の位置か: 段の全体が式なので、後ろの参照も式の一部で起動先でない
    (`$kind -eq 'foo' -and $_.Name -eq 'run'`。D-218)。"""
    word = _unquote(toks[j])
    after = toks[j + 1:]
    found = []
    if at_head and FOLDED_AI in word:
        found.append(("direct", after))
    elif word.replace(FOLDED, "") and _subcommand_at(toks, j + 1)[0] in ACTIONS:  # `$a -join ','` などは通す
        found.append(("wrapped", []))
    if at_head:
        first = relax_first if _plain_prefix(toks, j) else False
        found.extend(_script_runner_invocations(after, _runner_relax(idx, relax, first), tool, expr))
    return found


def _runner_relax(idx, relax, relax_first):
    """段 idx の python に、フォルダの絶対パスを起動と見ない緩めを当てるか。1 段 (relax) か、先頭の段 (D-192) か、全体が読むだけの
    コマンドのどの段か (ANY_SEGMENT。D-269)。"""
    return relax or relax_first == ANY_SEGMENT or (idx == 0 and bool(relax_first))


def _plain_prefix(toks, i):
    """python の前に読み飛ばした語 (toks[:i]) が、どれも環境変数の代入か。ループ (while / until)、
    待たない起動 (start)、time などの前置きがあれば偽: 後ろの段が python より先か同時に走りうる (D-192)。"""
    return all(ENV_ASSIGN.match(_unquote(t)) for t in toks[:i])


def _redirects_to_ai_cu(command, comments=False):
    """リダイレクトの先が ai-cu の名前 (拡張子を除く) のファイルになりうるか。起動の前に隣のファイルを作れる (D-165)。
    先は語の終わりまで読む (REDIRECT_TARGETS。D-270)。記述子の写しを取り除く前の字を渡す (`>&2/../ai-cu.exe` はファイルに書く)。
    引用符の外の `>` だけを、位置ごとに見る。引用符の中の `>` (`"a -> $b"`) は書き込みではない。続けて探す (finditer) と、
    引用符の中から読み始めた語が後ろの本物の先を呑む (`"a >b" c > "x"/ai-cu.exe`)。
    引用符の開閉を決められなければ真 (緩めない側)。comments は呼び出し元の分け方のコメントの読み (D-202)。
    語はコメントの頭で切る (コメントの中の引用符から後ろの行を呑むと、`>` ごとに重なって二乗になる)。"""
    states = _quote_states(command, comments=comments)
    if states is None:
        return True
    starts, end = [], len(command)  # (`>` の位置, 次のコメントの頭)
    for i in range(len(command) - 1, -1, -1):
        if states[i] == "#":
            end = i
        elif command[i] == ">" and states[i] is None:
            starts.append((i, end))
    words = {m.group(1) for r in REDIRECT_TARGETS for m in (r.match(command, i, e) for i, e in starts) if m}
    return any(_target_names_ai_cu(w) or _expands_to_launchable(w) for w in words)


def _target_names_ai_cu(word):
    """書き込み先の語 word の名前が、拡張子を除いて ai-cu の名前か (語の形のどれか。D-201)。
    引用符で始まる語は、閉じる引用符までの字も見る (PowerShell はそこで語を切る: `> "x\\ai-cu.exe"y.log`)。
    `:` はドライブ (`D:ai-cu.exe`) か別のストリーム (`ai-cu.exe:x`。前の名前のファイルもできる) の区切りなので、分けて見る。
    名前の端の点と空白 (`ai-cu.exe.`) は、端を落とした字の読み (_EDGE_NAME。D-220) が止める。"""
    head = [word[1:word.index(word[0], 1)]] if word[0] in "'\"" else []
    for form in _word_forms(word) + head:
        name = posixpath.basename(posixpath.normpath(form.replace("\\", "/")))  # `ai-cu.exe/x/..` は ai-cu.exe
        if any(BIN_NAME.match(os.path.splitext(n)[0].lower()) for n in name.split(":")):
            return True
    return False


def _expands_to_launchable(word):
    """書き込み先の語 word の名前に展開の字があり、起動できる名前になりうるか (D-270)。
    終わりが起動できない拡張子 (`$S/o-$N.log`) なら偽。ただし名前に `:` もあるとき (`$X:y.log` は X のストリーム) と、
    引用符も区切りも無い変数だけの先 (TARGET_VALUE) は、拡張子を問わず真。
    `\\` は区切りと読む (`C:\\t\\o-$n.log` を 1 つの名前にしない)。PowerShell の $null は捨て先。"""
    path = _dequote(word)
    if TARGET_NULL.fullmatch(path):
        return False
    if TARGET_VALUE.fullmatch(word):
        return True
    name = posixpath.basename(posixpath.normpath(path.replace("\\", "/"))).rstrip(TARGET_CLOSERS)  # `$X/x/..` は $X
    ext = os.path.splitext(name)[1].lower()
    return bool(TARGET_EXPANDS.search(name)) and (":" in name or not TARGET_EXT.fullmatch(ext) or ext in _launch_exts())


def _single_segment(command, keep_escaped=False, comments=False):
    """繋ぎ (; && || | 改行 $( など) の無い 1 段のコマンドか (D-165)。`2>&1` のような記述子の写しは数えない。
    1 段でも、リダイレクトの先が ai-cu の名前 (拡張子を除く) になりうるなら偽 (_redirects_to_ai_cu。D-270)。引用符の開閉を決められなければ偽 (閉じていない (D-192)、エスケープした引用符や $' (D-193))。
    keep_escaped が真なら、エスケープした区切りで切らない分け方 (D-200) の段で、comments が真なら、コメントを読み飛ばす
    分け方 (D-202) の段で数える。"""
    text = _prepare(command)
    scan = None if text is None else _scan(text, keep_escaped=keep_escaped, comments=comments)
    if scan is None or len([s for s, _ in scan if s.strip()]) != 1:
        return False
    return not _redirects_to_ai_cu(command, comments)


def _leading_segment_relaxable(command, keep_escaped=False, comments=False):
    """先頭の段 (文字列の頭から最初の繋ぎまで) が空でなく、その後ろの繋ぎが ; 改行 && || のどれかか、繋ぎが無いか (D-192)。
    順に実行する繋ぎなら、python が走る前に後ろの段は何もしない。パイプ・& は後ろの段と同時に、置き換え・かっこは
    先に走りうるので偽。&& と || は & より強く結び付く (a && b & c は python ごと裏で走る) ので、どこかに単独の &
    (|& の & を含む) があれば偽。CR、開閉を決められない引用符 (閉じていない、エスケープした引用符、$'。D-193)、ai-cu の名前になりうる先へのリダイレクト (D-270) も偽。
    先頭の段のヒアドキュメント (<<、<<<) は本文の置き換えが python より先に走り、改行が繋ぎに見えるので偽。
    バッククォートの区切りがどこかにあれば偽 (bash の置き換えは python より先に走る。D-193 で bash のバッククォート +
    改行を継続として消さなくなったので、理由はこちらだけになった)。
    keep_escaped が真なら、エスケープした区切りで切らない分け方 (D-200) の段と繋ぎで、comments が真なら、コメントを
    読み飛ばす分け方 (D-202) の段と繋ぎで決める。"""
    text = _prepare(command)
    scan = None if text is None else _scan(text, keep_escaped=keep_escaped, comments=comments)
    if scan is None or not scan[0][0].strip() or "<<" in scan[0][0] or _redirects_to_ai_cu(command, comments):
        return False
    conns = _connectors(scan)
    if "&" in conns or "`" in conns:
        return False
    return conns[0] in (None, ";", "\n", "&&", "||")


def _absolute_local(tok, tool):
    """ドライブつきの絶対パス (`X:/…` か `X:\\…`) ならそのパス、そうでなければ None (D-165)。
    Git Bash の `/x/…` は PowerShell 以外で `X:/…` に直す。Bash では引用符の無い `\\` はエスケープとして消えるので、
    引用符の無い逆スラッシュの語は見ない。UNC、ドライブ相対 (`X:foo`)、相対は None。"""
    raw = tok.strip()
    quoted = len(raw) >= 2 and raw[0] == raw[-1] and raw[0] in "\"'"
    if tool != "PowerShell" and "\\" in raw and not quoted:
        return None
    p = _unquote(raw)
    if tool != "PowerShell":
        p = GIT_BASH_DRIVE.sub(lambda m: m.group(1).upper() + ":", p, count=1)
    return p if DRIVE_ABS.match(p) else None


def _launch_exts():
    """拡張子の無い名前に OS やシェルが補いうる拡張子: 固定の一覧と、このプロセスの PATHEXT の和 (D-165)。"""
    exts = set(LAUNCH_EXTS)
    for e in (os.environ.get("PATHEXT") or "").split(";"):
        e = e.strip().lower()
        if e.startswith("."):
            exts.add(e)
    return exts


def _is_directory_not_binary(tok, tool):
    """絶対パスが実在するフォルダで、隣に起動できるファイル (`<パス>.exe` など) が無いか (D-165)。
    フォルダは起動できない。読めない・判定できないときは偽 (止める側)。"""
    try:
        p = _absolute_local(tok, tool)
        if p is None or not os.path.isdir(p):
            return False
        base = p.rstrip("/\\")
        return not any(os.path.exists(base + e) for e in _launch_exts())
    except Exception:
        return False


def _script_runner_invocations(rest, relax=False, tool=None, expr=False):
    """`python client.py <ai-cu のパス> <引数...>` の形: 引数の中の ai-cu のパスを起動として見る。
    パスが変数 (`$cu mcp`) か basename の途中に変数がある語 (`A$B click`。D-208) で、その後ろが実入力のサブコマンドなら、起動先が分からないので止める。
    値が .py のパスだと決まる変数 (_script_ref) は除く (D-241)。
    relax (1 段のコマンドか、先頭の段の python。_runner_relax) のときは、ai-cu という名前のフォルダの絶対パスを
    起動と見ずに次の語へ進む (D-165、D-192)。中身が ai-cu を名指す置き換えだけの語 (FOLDED_AI) は ai-cu のパスと同じに
    読む (`python c.py "$(which ai-cu)" click 1 2`。D-204)。その語で走査を終えず、後ろの語も読む (FOLDED として読み飛ばして
    いた直す前と同じく、後ろの ai-cu のパスや変数も見る)。"""
    found = []
    for idx, tok in enumerate(rest):
        raw = _unquote(tok)
        if FOLDED_AI in raw and not raw.strip(MARKS):
            found.append(("direct", rest[idx + 1:]))
            continue
        if BIN_NAME.match(_basename(tok)):
            if relax and _is_directory_not_binary(tok, tool):
                continue
            kind = _release_kind(tok, tool)
            return found + [(kind, rest[idx + 1:])]
        # 語の途中の変数も (`python c.py A$B click`。D-208)。PowerShell の参照は、段の全体が式のとき (expr) だけ外す (D-218)
        if BARE_VAR.match(raw) or _embedded_var(tok, expr):
            # 値が .py のパスだと決まる変数は、そのパスを字面で書いたときと同じに読み飛ばす (`S=c.py; python $S restore`。D-241)
            if not _script_ref(raw) and _subcommand_at(rest, idx + 1)[0] in ACTIONS:  # 後ろを写さない (二乗にしない。D-204)
                return found + [("wrapped", [])]
    return found


def violation(command, environ=None, tool=None, cwd=None, subagent=False):
    """deny すべき起動があれば True。release ビルドの実入力は、opt-in したセッションでだけ通す。cwd は作業ディレクトリ (無ければ
    根とみなす)。subagent なら opt-in を無いものとし、実入力のテストの起動も止める (D-219)。
    読みが内部で使う印の字 (MARKS と BARE) をコマンドに直に含むなら止める: 読みが印を消したり、印を置き換えの跡と
    読んだりして、字面の語が別の語に読める (D-201。差分のレビューで分かった)。"""
    if any(ch in command for ch in MARKS + BARE):
        return True
    plain = _read_plain(command, tool)
    if plain:
        command = plain[0]
    opted_in = manual_check_enabled(environ) and not subagent
    _PLACE.update(cwd=cwd if cwd and isinstance(cwd, str) else ROOT, moved=False, ignored=False, scripts=_script_vars(command, tool))
    _PLACE["quiet"] = bool(plain and plain[1])  # ほかの段が、フォルダの隣に起動できるファイルを作らない
    found = invocations(command, tool=tool)  # 先に全部読む (印は読みの途中で立つ)
    if subagent and _PLACE["ignored"]:
        return True
    for kind, args in found:
        if kind == "wrapped":
            return True
        if opted_in and (kind == "release" or (kind == "relative" and not _PLACE["moved"])):
            if not release_args_ok(args):
                return True
        elif not args_are_safe(args):
            return True
    return False


def _deny(reason):
    return {
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    }


def mcp_violation(name, args):
    """サブエージェントに断る MCP の道具の呼び出しなら True。読み取りの道具と dry_run だけを通し、知らない道具は止める (D-267)。"""
    if name[len(MCP_PREFIX):] in MCP_READ_ONLY:
        return False
    return not (isinstance(args, dict) and args.get("dry_run") is True)


def decide(event, environ=None):
    if event.get("hook_event_name") != "PreToolUse":
        return None
    name = event.get("tool_name")
    # サブエージェントの中の呼び出しにだけ agent_id が載る。agent_type は --agent で始めた主エージェントにも載るので見ない (D-219)
    subagent = bool(event.get("agent_id"))
    if isinstance(name, str) and name.startswith(MCP_PREFIX):
        return _deny(REASON_MCP) if subagent and mcp_violation(name, event.get("tool_input")) else None
    if name not in TOOLS:
        return None
    command = (event.get("tool_input") or {}).get("command") or ""
    if not violation(command, environ, name, event.get("cwd"), subagent):
        return None
    return _deny(REASON_SUBAGENT if subagent else REASON)


def decide_after_failure(event):
    """decide が例外で落ちたときの判定 (D-267)。コマンドに ai-cu か cargo の字があるときだけ止め、ほかは通す。入力の cwd には
    リポジトリの名前 (ai-cu) が常に入るので、入力の全体ではなくコマンドの字だけを見る。"""
    if not isinstance(event, dict) or event.get("hook_event_name") != "PreToolUse" or event.get("tool_name") not in TOOLS:
        return None
    args = event.get("tool_input")
    command = args.get("command") if isinstance(args, dict) else None
    if isinstance(command, str) and FAILURE_NAMES.search(FAILURE_NOISE.sub("", command)):
        return _deny(REASON_FAILURE)
    return None


def main():
    raw = sys.stdin.buffer.read().decode("utf-8", "replace")
    # PowerShell 経由や BOM 付き file 経由だと先頭に U+FEFF が付く
    event = json.loads(raw.lstrip("﻿ \r\n\t"))
    try:
        payload = decide(event)
    except Exception:
        payload = decide_after_failure(event)
    if payload is None:
        return
    sys.stdout.buffer.write(json.dumps(payload, ensure_ascii=True).encode("ascii"))


if __name__ == "__main__":
    try:
        main()
    except Exception:
        pass  # JSON として読めない入力では止めない (約束 1)。判定の途中の例外は main の中で受ける (D-267)
    sys.exit(0)
