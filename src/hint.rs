//! 失敗のとき (と `windows` の空の結果。D-074) の次の手 (hint) を、呼ばれ方 (CLI か MCP か) に合わせて選ぶ (D-056)。
//!
//! 既存の CLI の文 (`run` の `*_HINT` 定数と `ErrorKind::hint`) は一字一句変えない。変えた例外は docs/decisions.md にある
//! (最小化の次の手は D-182、前面の待ちの時間切れは D-248 など)。MCP の文は道具の名前で書き、
//! CLI の書き方 (`ai-cu ...`、`--shot`) を出さない。抜けを検査できるよう、文字列の対応表ではなく enum の総当たりで選ぶ。

use crate::error::ErrorKind;
use crate::run::{
    CAPTURE_OCCLUDED_HINT, CAPTURE_SENSITIVE_HINT, CLOSE_DENIED_HINT, CLOSE_DISABLED_HINT,
    CLOSE_NOT_FOUND_HINT, CLOSE_USER_ACTIVE_HINT, ELEVATED_HINT, FOCUS_DENIED_HINT,
    FOCUS_MINIMIZED_HINT, FOCUS_NOT_FOUND_HINT, FOCUS_REFUSED_HINT, FOCUS_USER_ACTIVE_HINT,
    HOST_CAPTURE_HINT, HOST_WINDOW_HINT, KEYBOARD_GUARD_HINT, MOUSE_GUARD_HINT, SCREEN_WAIT_HINT,
    SELF_WINDOW_HINT,
};

/// 呼ばれ方。TUI は CLI と同じ扱い
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    #[default]
    Cli,
    Mcp,
}

/// 状況に合わせた次の手の種類 (終了コードごとの既定より細かいもの)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// クリックする点の下が許可されていない (7)
    MouseGuard,
    /// 前面が許可されていない (7)
    KeyboardGuard,
    /// 管理者権限のウィンドウ (7)
    Elevated,
    /// マウスの入力の直前の前面が管理者権限の窓 (7。`reason: elevated_front`。D-265)。届く先の窓が許可されていても
    /// 捨てられるので、座標や対象を変えさせない。CLI と MCP で同じ文
    ElevatedFront,
    /// ボタンを押したままのマウスの束が 7 で断られ、前面が管理者権限の窓 (D-265)。後始末の離しも捨てられうるので、
    /// 離したとは言わない。`reason` は `elevated_front` とは限らない (点の窓などの 7 が先に当たったとき)。drag の離す直前の
    /// キー (`keys_before_release`) が 7 で断られたときにも使う (D-268)。CLI と MCP で同じ文
    ElevatedFrontMidway,
    /// ai-cu 自身を動かしている端末 (7。TUI からの実行)
    SelfWindow,
    /// ai-cu を起動した側のウィンドウ (7)
    HostWindow,
    /// 撮影と読み取りの対象が ai-cu を起動した側 (7)
    HostCapture,
    /// 撮る対象が別のウィンドウに隠れている (7)
    CaptureOccluded,
    /// 撮る対象が、日本語入力の予測や変換の候補の窓とみられる窓に隠れている (7。D-250)
    CaptureOccludedIme,
    /// 撮る矩形に、設定で拒否されたウィンドウが見えている (7。D-077)
    CaptureSensitive,
    /// 起動した側を特定できないので実入力をすべて断る (7。`reason: host_unknown`)
    HostUnknown,
    /// focus: 見つからない、閉じられた (11)
    FocusNotFound,
    /// focus: 最小化されている (11)
    FocusMinimized,
    /// focus: 前面 (キーの届く窓) が別のアプリで断られた (11。`reason: refused_other_app`。人が使っている、
    /// または前面のまま置かれている。D-156)。対象と同じアプリの別の窓は `FocusRefusedSameApp`
    FocusRefused,
    /// focus: 前面が端末のアプリ (ホストでない) で断られた (11。`reason` は `refused_other_app`。
    /// 既定のターミナルが開いた対象自身のコンソールの窓のことがある。D-159)。対象も同じ端末のアプリなら、
    /// 同じアプリの別の窓の文が先になる (D-259)
    FocusRefusedConsole,
    /// focus: 前面が対象と同じアプリの別の窓 (ホストでない) で断られた (11。`reason` は `refused_other_app`。D-259)
    FocusRefusedSameApp,
    /// focus: 前面は ai-cu を起動した側なのに断られた (11。`reason: refused_host_front`)
    FocusHostFront,
    /// focus: 断られ、前面を確かめられない (11。`reason: refused_unknown`)
    FocusRefusedUnknown,
    /// focus: 対象が許可されていない (7)
    FocusDenied,
    /// focus: 人が操作中 (10)
    FocusUserActive,
    /// close: 見つからない、WM_CLOSE を置けなかった (12。D-062)
    CloseNotFound,
    /// close: 対象が許可されていない (7)
    CloseDenied,
    /// close: 対象が前面で、人が操作中 (10)
    CloseUserActive,
    /// close: 対象がダイアログを開いていて無効 (7。`reason: target_disabled`)
    CloseDisabled,
    /// 実行の前に、キーかマウスのボタンが押されたまま (10。`reason: keys_held`。D-066)
    KeysHeld,
    /// windows: 一覧が空で、許可済みのプロセスが動いているが見える窓が無い (`hidden_allowed` が空でない。D-074)。
    /// 持ち主の実行ファイル名が許可の名前と違う窓は `other_windows` に数えられることも言う (D-179)
    WindowsHiddenAllowed,
    /// windows: 一覧が空で、`hidden_allowed` も `cloaked_allowed` も空 (許可に無いか、まだ起動していない。D-074、D-257)。
    /// 持ち主の実行ファイル名が許可の名前と違う窓は `other_windows` に数えられることも言う (D-179)
    WindowsEmpty,
    /// windows: 許可済みで cloaked の窓 (別の仮想デスクトップなど) を持つプロセスがある (`cloaked_allowed` が空でない。
    /// 一覧が空でなくても出す)。アプリが落ちたと決めないよう言う (D-257)
    WindowsCloaked,
    /// 画面の待ち (`wait_stable` / `wait_change`) の時間切れ (15。D-081)。CLI と MCP で同じ文
    ScreenWait,
    /// キーと文字の届く先のフォーカスがパスワード欄で、`general.password_input` が許していない (4。D-090)
    PasswordField,
    /// フォーカスの要素を確かめる間に前面のウィンドウが変わった (7。D-090)。新しい前面は許可された窓でもありうるので、
    /// 「許可されていない」と言う `KeyboardGuard` の文は使わない
    ForegroundChanged,
    /// 右クリックかドロップの点の下の要素がパスワード欄で、`general.password_input` が許していない (4。D-149)。
    /// 何も押していない。左クリックは断らない
    PasswordFieldMouse,
    /// 予告の間に人の入力が続き、上限 (lead_max_ms) まで静かにならなかった (10。`reason: lead_input`。D-093、D-184)
    LeadUserActive,
    /// 1 つの操作のキーの束の途中で、前面が別のプロセスに変わった (7。`reason: target_changed`。D-100)。
    /// 途中まで送ってあるので「何も送っていない」とは言わない
    TargetChanged,
    /// key_down で押したままの間 (操作の切れ目でも途中でも) に、前面が押した束の前面と別のプロセスに変わった
    /// (7。`reason: target_changed`。D-189)。「残りだけを送る」と言わず、key_down から送り直すよう案内する
    TargetChangedHeld,
    /// 入力の届く先が、操作列の `target` で指定したアプリの窓と違う (7。`reason: target_mismatch`。D-226)。
    /// 窓は許可されているので、許可の無い窓だと言う `MouseGuard` / `KeyboardGuard` の文は使わない
    TargetMismatch,
    /// ドラッグの途中 (実行器が押したままのボタンを持つ) のマウスの束がガードに断られた (7。D-132)。
    /// 途中まで送ってあり、窓を動かす drag は窓がカーソルの後から動くので、組み直し方を hint が持つ
    DragGuardMidway,
    /// ドラッグの途中の点の下が、許可された窓だが `target` のアプリの窓でない (7。`reason: target_mismatch`。D-226)。
    /// `DragGuardMidway` の「許可された窓が無かった」は事実と違うので使わない
    DragTargetMidway,
    /// drag の離す直前のキー (`keys_before_release`) を送る前の確かめで断られた (7、4、8。D-239)。押下と移動は送ってあり、
    /// ボタンは終点で離すので、取り消すつもりの引きがドロップとして働きうる。「何も送っていない」とは言わない
    DragKeysMidway,
    /// pixel: 読む点に、設定で拒否されたウィンドウが見えている (7。D-146)。shot 向けの region / window を示さない
    PixelSensitive,
    /// pixel: 人が操作中 (10。D-146)
    PixelUserActive,
    /// resize: 見つからないか、要求を置けなかった (12。D-150)。どちらも要求を置く前なので「変えていない」と言う
    ResizeNotFound,
    /// resize: 要求を置いた後の読み直しで窓が消えた (12、partial。D-150)。要求は届いているので「変えていない」と言わない
    ResizeGoneAfterRequest,
    /// resize: 対象が許可されていない (7。D-150)
    ResizeDenied,
    /// resize: 対象がダイアログを開いていて無効 (7。`reason: target_disabled`。D-150)
    ResizeDisabled,
    /// resize: 対象が前面で、人が操作中 (10。D-150)
    ResizeUserActive,
    /// resize: 対象が最小化か最大化されている (7。`reason: minimized` / `maximized`。D-150)。resize は元に戻さない
    /// (最小化は restore、最大化は人間に頼む。D-182)
    ResizeWindowState,
    /// resize: logical の大きさを物理に換算すると上限を超える (3。D-150)。窓を見つけた後に分かるので実行時に出る
    ResizeTooLarge,
    /// resize: 対象が応答していない (7。`reason: not_responding`。D-150)。要求を置くと後から効いて重なるので送らない
    ResizeNotResponding,
    /// マウスの点がどのモニターの上にも無い (7。`reason: off_monitor`。D-151)。CLI と MCP で同じ文
    OffMonitor,
    /// 点がカーソルの動く範囲 (ClipCursor) の外 (7 は送る前、6 は送った後。`reason: cursor_clipped`。D-151)。
    /// CLI と MCP で同じ文
    CursorClipped,
    /// 撮影の許可が無いときの、題名での名指し (focus / resize / minimize / restore / flash の title、close) の拒否 (4。D-152)。
    /// 検証と実行器の守りの重ねが共有する。CLI と MCP で同じ文
    TitleNamingDenied,
    /// clipboard: 人が操作中 (10。D-157)。前面によらず掛ける。ai-cu 自身の入力の直後も当たるので、置く順を案内する
    ClipboardUserActive,
    /// clipboard: 他のアプリがクリップボードを開いていて、試し直しの上限まで開けなかった (8、`reason: clipboard_busy`。
    /// D-157)。中身は変わっていない。CLI と MCP で同じ文
    ClipboardBusy,
    /// clipboard: 空にした後に置けず、空にして閉じた (8、partial。D-157)。人の元の中身は失われた。CLI と MCP で同じ文
    ClipboardEmptied,
    /// wait_for の foreground: 時間切れ (15。D-167)。人に前面にしてもらう待ちの待ち直しを許す。同じ始まりの後ろに、
    /// 長く待つ道を面ごとに 1 文足す: MCP は guide の節 wait_for (D-190)、CLI は `--retry-for-ms` (D-248)
    ForegroundWait,
    /// 撮影の window と一緒の region が窓の矩形に収まらない (12、`reason: region_outside_window`。D-178)。
    /// CLI と MCP で同じ文
    RegionOutsideWindow,
    /// minimize: 見つからないか、要求を置けなかった (12。D-182)。どちらも要求を置く前なので「最小化していない」と言う
    MinimizeNotFound,
    /// minimize: 要求を置いた後の読み直しで窓が消えた (12、partial。D-182)。要求は届いているので「最小化していない」と
    /// 言わない
    MinimizeGoneAfterRequest,
    /// minimize: 対象が許可されていない (7。D-182)
    MinimizeDenied,
    /// minimize: 対象がダイアログを開いていて無効 (7。`reason: target_disabled`。D-182)
    MinimizeDisabled,
    /// minimize: 対象が前面で、人が操作中 (10。D-182)
    MinimizeUserActive,
    /// minimize: 対象が応答していない (7。`reason: not_responding`。D-182)。要求を置くと後から効いて重なるので送らない
    MinimizeNotResponding,
    /// restore: 見つからないか、要求を置けなかった (12。D-182)。どちらも要求を置く前なので「戻していない」と言う
    RestoreNotFound,
    /// restore: 要求を置いた後の読み直しで窓が消えた (12、partial。D-182)。要求は届いているので「戻していない」と言わない
    RestoreGoneAfterRequest,
    /// restore: 対象が許可されていない (7。D-182)
    RestoreDenied,
    /// restore: 対象がダイアログを開いていて無効 (7。`reason: target_disabled`。D-182)
    RestoreDisabled,
    /// restore: 人が操作中 (10。前面によらず掛ける。D-182)
    RestoreUserActive,
    /// restore: 対象が応答していない (7。`reason: not_responding`。D-182)
    RestoreNotResponding,
    /// restore: 前面が起動した側でも対象と同じプロセスでもない (7。`reason: front_elsewhere`。D-182)
    RestoreFrontElsewhere,
    /// watch_responding: 見張る窓が見つからない (12。D-245)。操作に入る前なので何も送っていない
    WatchNotFound,
    /// watch_responding: 見張る窓が、問い合わせてよい相手でない (7。D-245)
    WatchDenied,
    /// end_session: 名指しの窓が見つからないか、プロセスを開けない (12。D-252)。どれも送る前なので「知らせていない」と言う
    EndSessionNotFound,
    /// end_session: 対象が許可されていないか、設定にかかわらず送らないプロセス (7。D-252)
    EndSessionDenied,
    /// end_session: 前面の窓が同じプロセスのもので、人が操作中 (10。D-252)
    EndSessionUserActive,
    /// scroll の until: 要素が見えないまま止まった (15、`reason: limit_reached` / `not_moving` / `timeout`。D-255)。
    /// 途中まで回した後にも返るので、「何も送っていない」と言う 15 の既定の文は使わない。CLI と MCP で同じ文
    ScrollUntil,
    /// background_click: 見つからないか、メッセージを置けなかった (12。D-260)。どちらも何も置いていない
    BackgroundClickNotFound,
    /// background_click: 対象が許可されていない (7。D-260)
    BackgroundClickDenied,
    /// background_click: 対象がダイアログを開いていて無効 (7。`reason: target_disabled`。D-260)
    BackgroundClickDisabled,
    /// background_click: 対象が前面で、人が操作中 (10。D-260)
    BackgroundClickUserActive,
    /// background_click: 対象が最小化されている (7。`reason: minimized`。D-260)
    BackgroundClickMinimized,
    /// background_click: 対象が応答していない (7。`reason: not_responding`。D-260)。置くと後から効いて重なるので置かない
    BackgroundClickNotResponding,
    /// background_click: 点が窓の中身の外 (7。`reason: outside_client`。D-260)。CLI と MCP で同じ文
    BackgroundClickOutside,
    /// background_click: 点の下が別のプロセスの子の窓か、表示の倍率が画面と違う窓 (7。`reason: other_process_child` /
    /// `dpi_scaled`。D-260)。CLI と MCP で同じ文
    BackgroundClickUnsupported,
    /// background_click: 押下は置いたが、離しを置けなかった (8、partial。D-260)。押下は届くので「押していない」とは
    /// 言わない。CLI と MCP で同じ文
    BackgroundClickDownOnly,
    /// flash: 見つからないか、送る前に窓が消えた (12。D-264)。どちらも何も送っていない
    FlashNotFound,
    /// flash: 対象が許可されていない (7。D-264)
    FlashDenied,
    /// flash: 対象が応答していない (7。`reason: not_responding`。D-264)。後からまとめて届くので送らない
    FlashNotResponding,
}

impl Hint {
    pub const ALL: [Hint; 89] = [
        Hint::MouseGuard,
        Hint::KeyboardGuard,
        Hint::Elevated,
        Hint::ElevatedFront,
        Hint::ElevatedFrontMidway,
        Hint::SelfWindow,
        Hint::HostWindow,
        Hint::HostCapture,
        Hint::CaptureOccluded,
        Hint::CaptureOccludedIme,
        Hint::CaptureSensitive,
        Hint::HostUnknown,
        Hint::FocusNotFound,
        Hint::FocusMinimized,
        Hint::FocusRefused,
        Hint::FocusRefusedConsole,
        Hint::FocusRefusedSameApp,
        Hint::FocusHostFront,
        Hint::FocusRefusedUnknown,
        Hint::FocusDenied,
        Hint::FocusUserActive,
        Hint::CloseNotFound,
        Hint::CloseDenied,
        Hint::CloseUserActive,
        Hint::CloseDisabled,
        Hint::KeysHeld,
        Hint::WindowsHiddenAllowed,
        Hint::WindowsEmpty,
        Hint::WindowsCloaked,
        Hint::ScreenWait,
        Hint::PasswordField,
        Hint::ForegroundChanged,
        Hint::LeadUserActive,
        Hint::TargetChanged,
        Hint::DragGuardMidway,
        Hint::PixelSensitive,
        Hint::PixelUserActive,
        Hint::PasswordFieldMouse,
        Hint::ResizeNotFound,
        Hint::ResizeDenied,
        Hint::ResizeDisabled,
        Hint::ResizeUserActive,
        Hint::ResizeWindowState,
        Hint::ResizeTooLarge,
        Hint::ResizeGoneAfterRequest,
        Hint::ResizeNotResponding,
        Hint::OffMonitor,
        Hint::CursorClipped,
        Hint::TitleNamingDenied,
        Hint::ClipboardUserActive,
        Hint::ClipboardBusy,
        Hint::ClipboardEmptied,
        Hint::ForegroundWait,
        Hint::RegionOutsideWindow,
        Hint::MinimizeNotFound,
        Hint::MinimizeGoneAfterRequest,
        Hint::MinimizeDenied,
        Hint::MinimizeDisabled,
        Hint::MinimizeUserActive,
        Hint::MinimizeNotResponding,
        Hint::RestoreNotFound,
        Hint::RestoreGoneAfterRequest,
        Hint::RestoreDenied,
        Hint::RestoreDisabled,
        Hint::RestoreUserActive,
        Hint::RestoreNotResponding,
        Hint::RestoreFrontElsewhere,
        Hint::TargetChangedHeld,
        Hint::TargetMismatch,
        Hint::DragTargetMidway,
        Hint::DragKeysMidway,
        Hint::WatchNotFound,
        Hint::WatchDenied,
        Hint::EndSessionNotFound,
        Hint::EndSessionDenied,
        Hint::EndSessionUserActive,
        Hint::ScrollUntil,
        Hint::BackgroundClickNotFound,
        Hint::BackgroundClickDenied,
        Hint::BackgroundClickDisabled,
        Hint::BackgroundClickUserActive,
        Hint::BackgroundClickMinimized,
        Hint::BackgroundClickNotResponding,
        Hint::BackgroundClickOutside,
        Hint::BackgroundClickUnsupported,
        Hint::BackgroundClickDownOnly,
        Hint::FlashNotFound,
        Hint::FlashDenied,
        Hint::FlashNotResponding,
    ];
}

/// background_click: 名指しの窓が無いか、メッセージを置けなかった (12。CLI。D-260)
pub const BACKGROUND_CLICK_NOT_FOUND_HINT: &str = "押していない。その実行ファイル名と hwnd に合う、見えているウィンドウが無い (もう閉じている場合を含む) か、メッセージを置けなかった (どちらかは error.message)。`ai-cu windows` で名前と hwnd を確かめる";
/// background_click: 名指しの窓が無いか、メッセージを置けなかった (12。MCP。D-260)
const MCP_BACKGROUND_CLICK_NOT_FOUND_HINT: &str = "押していない。その実行ファイル名と hwnd に合う、見えているウィンドウが無い (もう閉じている場合を含む) か、メッセージを置けなかった (どちらかは error.message)。windows の道具で名前と hwnd を確かめる";
/// background_click: 対象が許可されていない (7。D-260)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const BACKGROUND_CLICK_DENIED_HINT: &str =
    "押していない。押そうとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える";
/// background_click: 対象が無効 (7、`reason: target_disabled`。CLI。D-260)
pub const BACKGROUND_CLICK_DISABLED_HINT: &str = "押していない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、人も中を押せない状態なので押さなかった。`ai-cu windows` と撮影でダイアログを確かめ、どう答えるかは人間に聞く";
/// background_click: 対象が無効 (7、`reason: target_disabled`。MCP。D-260)
const MCP_BACKGROUND_CLICK_DISABLED_HINT: &str = "押していない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、人も中を押せない状態なので押さなかった。windows の道具と撮影でダイアログを確かめ、どう答えるかは人間に聞く";
/// background_click: 対象が前面で、人が操作中 (10。CLI。D-260)。close の文 (D-172) の型
pub const BACKGROUND_CLICK_USER_ACTIVE_HINT: &str = "押していない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので押さなかった。同じ操作列の ai-cu の入力の後に人の入力が無ければ断らない (別の呼び出しの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず background_click だけの操作列を別の呼び出しで再試行する。直前の呼び出しから capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は数秒待って 1 回だけにし、だめなら人間に確かめる";
/// background_click: 対象が前面で、人が操作中 (10。MCP。D-260、D-186)
const MCP_BACKGROUND_CLICK_USER_ACTIVE_HINT: &str = "押していない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので押さなかった。この MCP の ai-cu の入力 (前の呼び出しを含む) の後に人の入力が無ければ断らない (別のプロセスの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に人の入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず background_click だけの操作列を別の呼び出しで再試行する。人の入力の後 capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は status の道具の retry_after_ms だけ待って 1 回だけにし、だめなら人間に確かめる";
/// background_click: 対象が最小化されている (7、`reason: minimized`。CLI。D-260)
pub const BACKGROUND_CLICK_MINIMIZED_HINT: &str = "押していない。対象のウィンドウは最小化されている。`ai-cu restore PROCESS --hwnd HWND` (操作列なら restore) で前面を変えずに戻し、find で center を取り直してからやり直す (restore が front_elsewhere で断られたら、人間に戻してもらう)";
/// background_click: 対象が最小化されている (7、`reason: minimized`。MCP。D-260)
const MCP_BACKGROUND_CLICK_MINIMIZED_HINT: &str = "押していない。対象のウィンドウは最小化されている。restore の道具 (操作列なら restore) で前面を変えずに戻し、find で center を取り直してからやり直す (restore が front_elsewhere で断られたら、人間に戻してもらう)";
/// background_click: 対象が応答していない (7、`reason: not_responding`。CLI。D-260)
pub const BACKGROUND_CLICK_NOT_RESPONDING_HINT: &str = "押していない。対象のウィンドウが応答していない (メッセージを処理していない) ので、押下を置くと後から効いて重なりうるため置かなかった。数秒待って `ai-cu windows` と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// background_click: 対象が応答していない (7、`reason: not_responding`。MCP。D-260)
const MCP_BACKGROUND_CLICK_NOT_RESPONDING_HINT: &str = "押していない。対象のウィンドウが応答していない (メッセージを処理していない) ので、押下を置くと後から効いて重なりうるため置かなかった。数秒待って windows の道具と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// background_click: 点が窓の中身の外 (7、`reason: outside_client`。D-260)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const BACKGROUND_CLICK_OUTSIDE_HINT: &str = "押していない。点が対象のウィンドウの中身の外にある。窓が動いたか大きさが変わったかもしれないので、find で要素の center を取り直してからやり直す。タイトルバー、枠、スクロールバーは background_click では押せない (押すなら focus してから click)";
/// background_click: 別のプロセスの子の窓か、倍率の違う窓 (7、`reason: other_process_child` / `dpi_scaled`。D-260)。
/// コマンドの書き方を含まないので CLI と MCP で同じ
pub const BACKGROUND_CLICK_UNSUPPORTED_HINT: &str = "押していない。この点は background_click では押せない (error.reason が other_process_child なら、点の下が別のプロセスの子の窓。dpi_scaled なら、窓の表示の倍率が画面と違うか確かめられず、押す点がずれうる)。繰り返さず、focus で前面にしてから click する";
/// background_click: 押下だけ置けた (8、partial。D-260)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const BACKGROUND_CLICK_DOWN_ONLY_HINT: &str = "押下のメッセージは置いたが、離しは置けなかった。アプリは押されたままだと思っているかもしれない。押し直さず、windows で窓があるかを見て、撮るか find・text で読んで今の状態を確かめる。押されたままに見えるなら人間に伝える";

/// flash: 名指しの窓が無いか、送る前に消えた (12。CLI。D-264)
pub const FLASH_NOT_FOUND_HINT: &str = "点滅させていない。その実行ファイル名 (と題名、hwnd) に合う、見えているウィンドウが無い (送る前に閉じた場合を含む)。`ai-cu windows` で名前と題名と hwnd を確かめる";
/// flash: 名指しの窓が無いか、送る前に消えた (12。MCP。D-264)
const MCP_FLASH_NOT_FOUND_HINT: &str = "点滅させていない。その実行ファイル名 (と題名、hwnd) に合う、見えているウィンドウが無い (送る前に閉じた場合を含む)。windows の道具 で名前と題名と hwnd を確かめる";
/// flash: 対象が許可されていない (7。D-264)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const FLASH_DENIED_HINT: &str = "点滅させていない。点滅させようとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える";
/// flash: 対象が応答していない (7、`reason: not_responding`。CLI。D-264)
pub const FLASH_NOT_RESPONDING_HINT: &str = "点滅させていない。対象のウィンドウが応答していない (メッセージを処理していない) ので、送ると後からまとめて届くため送らなかった。数秒待って `ai-cu windows` と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// flash: 対象が応答していない (7、`reason: not_responding`。MCP。D-264)
const MCP_FLASH_NOT_RESPONDING_HINT: &str = "点滅させていない。対象のウィンドウが応答していない (メッセージを処理していない) ので、送ると後からまとめて届くため送らなかった。数秒待って windows の道具 と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";

/// マウスの入力の直前の前面が管理者権限の窓 (7、`elevated_front`。D-265)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const ELEVATED_FRONT_HINT: &str = "何も送っていない。前面の窓 (error.detail.window) が管理者権限で動いていて、その間はどの窓へのマウスの入力も OS が捨てる。座標や対象を変えても通らない。人間に、別の窓をクリックして前面を替えてもらってから送り直す";
/// ボタンを押したまま断られ、前面が管理者権限の窓 (7。D-265。drag の離す直前のキーの 7 も。D-268)。`error.detail.window` は別の窓のことがあるので指さない。
/// コマンドの書き方を含まないので CLI と MCP で同じ
pub const ELEVATED_FRONT_MIDWAY_HINT: &str = "途中まで送った。ボタンを押している間に、管理者権限の窓が前面になり、その間はマウスの入力を OS が捨てるので、残りを送らずに止めた。押したボタンを離す入力も届いていないことがある。人間に、別の窓を前面にして、マウスの同じボタン (修飾キーつきなら、そのキーも) を 1 回押して離してもらう。その後、画面の状態と座標を読み直してから組み直す (同じ始点と終点で送り直さない)";

/// scroll の until: 要素が見えないまま止まった (15。D-255)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const SCROLL_UNTIL_HINT: &str = "要素が見えないまま scroll を止めた。error.detail.clicks_sent のノッチだけ途中まで回してある (0 なら何も送っていない) ので、同じ操作をそのまま打ち直さず、find か shot で今の位置を見てから次を決める。error.reason が limit_reached なら、clicks の向き (符号) と上限 (絶対値) を見直す。not_moving なら、回す点 (x と y) がスクロールする器の上にあるか、もう端に着いていないかを確かめる。timeout なら timeout_ms を見直す。error.detail.element が null なら、合う要素が木に無いので、要素の名前と種類を確かめる";
/// end_session: 名指しの窓が無いか、プロセスを開けない (12。CLI。D-252)
pub const END_SESSION_NOT_FOUND_HINT: &str = "終了は知らせていない。その実行ファイル名と hwnd に合うウィンドウが無い (もう閉じている場合を含む) か、対象のプロセスを開けなかった (どちらかは error.message)。`ai-cu windows --include-hidden` で名前と hwnd を確かめる";
/// end_session: 名指しの窓が無いか、プロセスを開けない (12。MCP。D-252)
const MCP_END_SESSION_NOT_FOUND_HINT: &str = "終了は知らせていない。その実行ファイル名と hwnd に合うウィンドウが無い (もう閉じている場合を含む) か、対象のプロセスを開けなかった (どちらかは error.message)。windows の道具 (隠れた窓なら include_hidden: true) で名前と hwnd を確かめる";
/// end_session: 知らせてよい相手でない (7。D-252)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const END_SESSION_DENIED_HINT: &str = "終了は知らせていない。対象は、終わらせる知らせを送ってよい相手ではない (error.message に理由)。許可か、終わらせてよいアプリかは人間が決める。別の手で終わらせようとせず、何をしたいかを人間に伝える";
/// end_session: 前面の窓が同じプロセスで、人が操作中 (10。CLI。D-252)。close の文 (D-172) の型
pub const END_SESSION_USER_ACTIVE_HINT: &str = "終了は知らせていない。前面のウィンドウが対象と同じプロセスのもの (知らせると一緒に終わりうる) で、人がマウスやキーボードを使っている最中なので送らなかった。同じ操作列の ai-cu の入力の後に人の入力が無ければ断らない (別の呼び出しの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず end_session だけの操作列を別の呼び出しで再試行する。直前の呼び出しから capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は数秒待って 1 回だけにし、だめなら人間に確かめる";
/// end_session: 前面の窓が同じプロセスで、人が操作中 (10。MCP。D-252、D-186)
const MCP_END_SESSION_USER_ACTIVE_HINT: &str = "終了は知らせていない。前面のウィンドウが対象と同じプロセスのもの (知らせると一緒に終わりうる) で、人がマウスやキーボードを使っている最中なので送らなかった。この MCP の ai-cu の入力 (前の呼び出しを含む) の後に人の入力が無ければ断らない (別のプロセスの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に人の入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず end_session だけの操作列を別の呼び出しで再試行する。人の入力の後 capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は status の道具の retry_after_ms だけ待って 1 回だけにし、だめなら人間に確かめる";

/// watch_responding: 見張る窓が無い (12。CLI。D-245)
pub const WATCH_NOT_FOUND_HINT: &str = "何も送っていない。watch_responding で見張る窓が無いので、操作に入らなかった。`ai-cu windows` で実行ファイル名 (と hwnd) を確かめる。操作列の中でアプリの起動を待つつもりだったなら、起動を待つ run と測る run に分ける (窓は始めに在ること)";
/// watch_responding: 見張る窓が無い (12。MCP。D-245)
const MCP_WATCH_NOT_FOUND_HINT: &str = "何も送っていない。watch_responding で見張る窓が無いので、操作に入らなかった。windows の道具で実行ファイル名 (と hwnd) を確かめる。操作列の中でアプリの起動を待つつもりだったなら、起動を待つ run と測る run に分ける (窓は始めに在ること)";
/// watch_responding: 見張る窓が、問い合わせてよい相手でない (7。D-245)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const WATCH_DENIED_HINT: &str = "何も送っていない。watch_responding で見張ろうとしたウィンドウは、応答を問い合わせてよい相手ではない (error.message に理由)。見張らずに操作するなら watch_responding を外す。何を許可してほしいかは人間に伝える";

/// minimize: 応答しない窓 (7、`reason: not_responding`。CLI。D-182)。resize の文の型
pub const MINIMIZE_NOT_RESPONDING_HINT: &str = "窓は最小化していない。対象のウィンドウが応答していない (メッセージを処理していない) ので、要求を置くと後から効いて重なりうるため送らなかった。数秒待って `ai-cu windows` と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// minimize: 応答しない窓 (MCP。D-182)
const MCP_MINIMIZE_NOT_RESPONDING_HINT: &str = "窓は最小化していない。対象のウィンドウが応答していない (メッセージを処理していない) ので、要求を置くと後から効いて重なりうるため送らなかった。数秒待って windows の道具と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// minimize: 見つからないか、要求を置けなかった (12。CLI。D-182)
pub const MINIMIZE_NOT_FOUND_HINT: &str = "窓は最小化していない。その実行ファイル名 (と題名) の見えているウィンドウが無い (最小化の要求を置く前に消えた場合を含む)。`ai-cu windows` で名前と題名を確かめる";
/// minimize: 見つからないか、要求を置けなかった (12。MCP。D-182)
const MCP_MINIMIZE_NOT_FOUND_HINT: &str = "窓は最小化していない。その実行ファイル名 (と題名) の見えているウィンドウが無い (最小化の要求を置く前に消えた場合を含む)。windows の道具で名前と題名を確かめる";
/// minimize: 要求を置いた後に窓が消えた (12、partial。CLI。D-182)
pub const MINIMIZE_GONE_AFTER_REQUEST_HINT: &str = "最小化の要求は置いた。その後の読み直しで窓が消えた (閉じられたなど) ので、最小化されたかは確かめられない。同じ minimize を打ち直さず、`ai-cu windows` で窓があるかと minimized を確かめる";
/// minimize: 要求を置いた後に窓が消えた (12、partial。MCP。D-182)
const MCP_MINIMIZE_GONE_AFTER_REQUEST_HINT: &str = "最小化の要求は置いた。その後の読み直しで窓が消えた (閉じられたなど) ので、最小化されたかは確かめられない。同じ minimize を打ち直さず、windows の道具で窓があるかと minimized を確かめる";
/// minimize: 対象が許可されていない (7。D-182)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const MINIMIZE_DENIED_HINT: &str = "窓は最小化していない。最小化しようとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える";
/// minimize: 無効な窓 (7、`reason: target_disabled`。CLI。D-182)
pub const MINIMIZE_DISABLED_HINT: &str = "窓は最小化していない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、人も最小化のボタンを押せない状態なので最小化しなかった。`ai-cu windows` と撮影でダイアログを確かめ、どう答えるかは人間に聞く";
/// minimize: 無効な窓 (MCP。D-182)
const MCP_MINIMIZE_DISABLED_HINT: &str = "窓は最小化していない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、人も最小化のボタンを押せない状態なので最小化しなかった。windows の道具と撮影でダイアログを確かめ、どう答えるかは人間に聞く";
/// minimize: 対象が前面で人が操作中 (10。CLI。D-182)。resize の文 (D-172) の型
pub const MINIMIZE_USER_ACTIVE_HINT: &str = "窓は最小化していない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので最小化しなかった。同じ操作列の ai-cu の入力の後に人の入力が無ければ断らない (別の呼び出しの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず minimize だけを別の呼び出しで再試行する。直前の呼び出しから capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は数秒待って 1 回だけにし、だめなら人間に確かめる";
/// minimize: 対象が前面で人が操作中 (10。MCP。D-182、D-186)
const MCP_MINIMIZE_USER_ACTIVE_HINT: &str = "窓は最小化していない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので最小化しなかった。この MCP の ai-cu の入力 (前の呼び出しを含む) の後に人の入力が無ければ断らない (別のプロセスの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に人の入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず minimize だけを別の呼び出しで再試行する。人の入力の後 capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は status の道具の retry_after_ms だけ待って 1 回だけにし、だめなら人間に確かめる";
/// restore: 応答しない窓 (7、`reason: not_responding`。CLI。D-182)。minimize の文の型 (最小化の窓は撮れないので
/// 撮影は勧めない)
pub const RESTORE_NOT_RESPONDING_HINT: &str = "窓は戻していない。対象のウィンドウが応答していない (メッセージを処理していない) ので、要求を置くと後から効いて重なりうるため送らなかった。数秒待って `ai-cu windows` で窓があるかを確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// restore: 応答しない窓 (MCP。D-182)
const MCP_RESTORE_NOT_RESPONDING_HINT: &str = "窓は戻していない。対象のウィンドウが応答していない (メッセージを処理していない) ので、要求を置くと後から効いて重なりうるため送らなかった。数秒待って windows の道具で窓があるかを確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// restore: 見つからないか、要求を置けなかった (12。CLI。D-182)
pub const RESTORE_NOT_FOUND_HINT: &str = "窓は戻していない。その実行ファイル名 (と題名) のウィンドウが無い (戻す要求を置く前に消えた場合を含む)。`ai-cu windows` で名前と題名と minimized を確かめる";
/// restore: 見つからないか、要求を置けなかった (12。MCP。D-182)
const MCP_RESTORE_NOT_FOUND_HINT: &str = "窓は戻していない。その実行ファイル名 (と題名) のウィンドウが無い (戻す要求を置く前に消えた場合を含む)。windows の道具で名前と題名と minimized を確かめる";
/// restore: 要求を置いた後に窓が消えた (12、partial。CLI。D-182)
pub const RESTORE_GONE_AFTER_REQUEST_HINT: &str = "戻す要求は置いた。その後の読み直しで窓が消えた (閉じられたなど) ので、戻ったかは確かめられない。同じ restore を打ち直さず、`ai-cu windows` で窓があるかと minimized を確かめる";
/// restore: 要求を置いた後に窓が消えた (12、partial。MCP。D-182)
const MCP_RESTORE_GONE_AFTER_REQUEST_HINT: &str = "戻す要求は置いた。その後の読み直しで窓が消えた (閉じられたなど) ので、戻ったかは確かめられない。同じ restore を打ち直さず、windows の道具で窓があるかと minimized を確かめる";
/// restore: 対象が許可されていない (7。D-182)。コマンドの書き方を含まないので CLI と MCP で同じ
pub const RESTORE_DENIED_HINT: &str = "窓は戻していない。戻そうとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える";
/// restore: 無効な窓 (7、`reason: target_disabled`。CLI。D-182)
pub const RESTORE_DISABLED_HINT: &str = "窓は戻していない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) なので戻さなかった。`ai-cu windows` でダイアログを確かめ、どう答えるかは人間に聞く";
/// restore: 無効な窓 (MCP。D-182)
const MCP_RESTORE_DISABLED_HINT: &str = "窓は戻していない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) なので戻さなかった。windows の道具でダイアログを確かめ、どう答えるかは人間に聞く";
/// restore: 人が操作中 (10。前面によらない。CLI。D-182)。minimize の文 (D-172) の型
pub const RESTORE_USER_ACTIVE_HINT: &str = "窓は戻していない。人がマウスやキーボードを使っている最中なので、画面に窓を出さないよう戻さなかった (restore は対象が前面に無くても人の操作中は断る)。同じ操作列の ai-cu の入力の後に人の入力が無ければ断らない (別の呼び出しの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず restore だけを別の呼び出しで再試行する。直前の呼び出しから capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は数秒待って 1 回だけにし、だめなら人間に確かめる";
/// restore: 人が操作中 (10。MCP。D-182、D-186)
const MCP_RESTORE_USER_ACTIVE_HINT: &str = "窓は戻していない。人がマウスやキーボードを使っている最中なので、画面に窓を出さないよう戻さなかった (restore は対象が前面に無くても人の操作中は断る)。この MCP の ai-cu の入力 (前の呼び出しを含む) の後に人の入力が無ければ断らない (別のプロセスの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に人の入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず restore だけを別の呼び出しで再試行する。人の入力の後 capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は status の道具の retry_after_ms だけ待って 1 回だけにし、だめなら人間に確かめる";
/// restore: 前面が起動した側でも対象と同じプロセスでもない (7、`reason: front_elsewhere`。CLI。D-182)。
/// 自分の minimize で前面が移っただけなら断らないので、最小化してから戻す手順は 1 つの操作列に入れる (D-230)
pub const RESTORE_FRONT_ELSEWHERE_HINT: &str = "窓は戻していない。前面が ai-cu を起動した側 (端末) でも対象と同じアプリでもない (人が別のアプリを使っているか、前面が無い) ので、人の作業中に窓を出さないよう戻さなかった。自分の minimize で前面が移っただけなら断らない (前面だった窓を同じ操作列で最小化し、その後に人の入力が無く、前面が移った先のままのとき)。最小化してから戻す手順なら、minimize と restore を 1 つの操作列に入れる (CLI の別々の呼び出しは覚えない)。error.detail.window が今の前面、foreground_is_host が前面が起動した側か。人間に窓を戻してもらう (タスクバーのボタンのクリックでよい) か、端末か同じアプリが前面のときに 1 回だけやり直す。人間が戻したら `ai-cu windows` で minimized が false になったかを確かめてから focus する。前面を移そうとして click、Alt+Tab、他のツールを使わない";
/// restore: 前面が起動した側でも対象と同じプロセスでもない (MCP。D-182)。前の呼び出しの minimize も数える (D-230)
const MCP_RESTORE_FRONT_ELSEWHERE_HINT: &str = "窓は戻していない。前面がこの道具を起動した側 (あなたの端末) でも対象と同じアプリでもない (人が別のアプリを使っているか、前面が無い) ので、人の作業中に窓を出さないよう戻さなかった。自分の minimize で前面が移っただけなら断らない (前面だった窓を前の呼び出しか同じ操作列で最小化し、その後に人の入力が無く、前面が移った先のままのとき)。最小化した後でも、その後に人の入力があったか前面が替わっていれば断る。error.detail.window が今の前面、foreground_is_host が前面が起動した側か。人間に窓を戻してもらう (タスクバーのボタンのクリックでよい) か、端末か同じアプリが前面のときに 1 回だけやり直す。人間が戻したら windows の道具で minimized が false になったかを確かめてから focus する。前面を移そうとして click、Alt+Tab、他のツールを使わない";
/// 撮影の window と一緒の region が、画面で切り詰めた窓の矩形に収まらない (12、`reason: region_outside_window`。
/// D-178)。道具やサブコマンドの名前の書き方を含まない文なので、CLI と MCP で同じ
pub const REGION_OUTSIDE_WINDOW_HINT: &str = "何も撮っていない。region は画面の座標で、対象の窓の中に収まる必要がある (窓が動いたか大きさが変わった)。今の窓の矩形 (error.detail.window.rect) の中に region を作り直す (要素の位置は find で取り直す)";

/// wait_for の foreground の時間切れ (15。CLI。D-167)。人の操作の待ちだけ、同じ条件での待ち直しを許す。
/// `MCP_FOREGROUND_WAIT_HINT` と同じ始まり (D-167 の文) の後ろに、`--retry-for-ms` で裏で待つ 1 文を足す (D-248。
/// 既存の CLI の文を変えない決まりの例外で、利用者の決定)。absent の時間切れと `run` の wait_for、TUI の結果の画面にも
/// 付くので、「前面になるのを待っていて」の条件と「この待ちだけを」の言い方にする (済んだ操作を打ち直させない)
pub const FOREGROUND_WAIT_HINT: &str = "対象の窓が時間内に前面にならなかった (absent なら前面のままだった)。何も送っていない。人に対象の窓を前面にしてもらうのを待っているなら、同じ条件で待ち直してよい (人の操作の待ちは「同じ条件で繰り返し待たない」の例外)。待ち直す前に、人に頼んだかと、windows の foreground で今の前面を確かめる (対象が開いたダイアログが前面なら、windows ではダイアログが foreground になるが、この待ちは前面と数える)。前面にしようとして click、Alt+Tab、他のツールを使わない。前面になるのを待っていて、人がいつ戻るか分からないなら、この待ちだけを `ai-cu wait-for <process> --foreground --retry-for-ms <合計のミリ秒>` に替えて、シェルの裏で待つ (時間切れのたびに打ち直す輪は書かない。書き方は `ai-cu guide --section wait_for`)";
/// wait_for の foreground の時間切れ (15。MCP。D-190)。`FOREGROUND_WAIT_HINT` と同じ始まり (`concat!` は const を参照
/// できないので写して書き、同じことをテストで確かめる) の後ろに、呼び出しの制限時間を越えて待つ道を足す。
/// コマンドの書き方は出さず、guide の節 wait_for を指す (D-056、D-247)。条件と「この待ちだけを」の言い方は CLI の文と同じ
const MCP_FOREGROUND_WAIT_HINT: &str = "対象の窓が時間内に前面にならなかった (absent なら前面のままだった)。何も送っていない。人に対象の窓を前面にしてもらうのを待っているなら、同じ条件で待ち直してよい (人の操作の待ちは「同じ条件で繰り返し待たない」の例外)。待ち直す前に、人に頼んだかと、windows の foreground で今の前面を確かめる (対象が開いたダイアログが前面なら、windows ではダイアログが foreground になるが、この待ちは前面と数える)。前面にしようとして click、Alt+Tab、他のツールを使わない。前面になるのを待っていて、人がいつ戻るか分からず呼び出しの制限時間を越えて待つなら、この待ちだけを、guide の section: \"wait_for\" の foreground の項にある、シェルから裏で待つ書き方に替える (windows の出力を読み続ける輪は書かない)";
/// clipboard: 人が操作中 (CLI。D-157)。D-172 の前の close の言い方にそろえた (clipboard は同じ操作列の自分の入力も
/// 人の操作に数えるまま。D-172 の範囲の外)
pub const CLIPBOARD_USER_ACTIVE_HINT: &str = "クリップボードは書き換えていない。人がマウスやキーボードを使っている最中 (ai-cu 自身の入力の直後も含む) なので置かなかった (クリップボードは前面のアプリによらず 1 つなので、人のコピーと貼り付けを壊さない)。clipboard は入力の前に置く ([clipboard, click 欄, key ctrl+v])。入力の後に置くなら、前に 3 秒以上の wait を置くか、clipboard を別の呼び出しにする。そうでなければ数秒待って 1 回だけ再試行し、だめなら人間に確かめる";
/// clipboard: 人が操作中 (MCP。D-073、D-157)。待つ時間は `status` の `retry_after_ms`
const MCP_CLIPBOARD_USER_ACTIVE_HINT: &str = "クリップボードは書き換えていない。人がマウスやキーボードを使っている最中 (ai-cu 自身の入力の直後も含む) なので置かなかった (クリップボードは前面のアプリによらず 1 つなので、人のコピーと貼り付けを壊さない)。clipboard は入力の前に置く ([clipboard, click 欄, key ctrl+v])。入力の後に置くなら、前に 3 秒以上の wait を置くか、clipboard を別の呼び出しにする。そうでなければ status の道具の retry_after_ms だけ待って 1 回だけ再試行し、だめなら人間に確かめる";
/// clipboard: 他のアプリが開いていた (CLI と MCP で同じ文。D-157)。D-065 の前置きの後に読まれても食い違わないよう、
/// 打ち直すのは clipboard の手だけと書く
pub const CLIPBOARD_BUSY_HINT: &str = "クリップボードは書き換えていない。別のアプリがクリップボードを開いていた (最後の失敗の値は message)。少し待って clipboard の手だけを 1 回置き直す (前の手は打ち直さない)。続くなら人間に確かめる";
/// clipboard: 空にした後に置けなかった (CLI と MCP で同じ文。D-157)
pub const CLIPBOARD_EMPTIED_HINT: &str = "クリップボードは空になった (元の中身は戻らない)。置き直すなら clipboard の手だけを 1 回 (前の手は打ち直さない)。だめなら人間に伝える";

/// 撮影の許可が無いときの、題名での名指し (focus / resize / minimize / restore / flash の title、close) の拒否 (4。D-152)。
/// 検証は呼ばれ方を知らないので、CLI と MCP で同じ文 (道具とキーの名前だけで書く。`BUILTIN_HINT` と同じ形)
pub const TITLE_NAMING_HINT: &str = "題名での名指しは、撮影の許可 (windows と同じ) が無いので断った。focus、resize、minimize、restore、flash は title の指定を外し、process だけで名指しすれば通る (結果の title は null)。close (title が必須) と、題名で窓を選び分けたいときは、人間に撮影の許可を頼む。error.fix があれば、その文をそのまま人間に伝える (設定は自分で書き換えない)";

/// マウスの点がモニターの隙間にある (CLI と MCP で同じ文。道具やサブコマンドの名前を含まない。D-151)
pub const OFF_MONITOR_HINT: &str = "何も送っていない。点がモニターの間の隙間 (どのモニターにも映らない所) にある。OS がカーソルを近いモニターへ寄せるので、見えている窓の中の点を選び直す";
/// 点がカーソルの動く範囲 (ClipCursor) の外 (CLI と MCP で同じ文。7 と 6 が共有する。D-151)
pub const CURSOR_CLIPPED_HINT: &str = "別のアプリ (ゲーム、リモートデスクトップなど) がカーソルの動く範囲を絞っている (error.detail.clip)。範囲の中の点を使うか、範囲を絞っているアプリを人間に確かめてもらう。7 なら何も送っていない。6 で drag の途中なら、窓が途中まで動いていることがあるので、窓の矩形を読み直してから組み直す";

/// resize: 対象が応答していない (CLI。D-150)
pub const RESIZE_NOT_RESPONDING_HINT: &str = "窓の大きさは変えていない。対象のウィンドウが応答していない (メッセージを処理していない) ので、要求を置くと後から効いて重なりうるため送らなかった。数秒待って `ai-cu windows` と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";
/// resize: 対象が応答していない (MCP。D-150)
const MCP_RESIZE_NOT_RESPONDING_HINT: &str = "窓の大きさは変えていない。対象のウィンドウが応答していない (メッセージを処理していない) ので、要求を置くと後から効いて重なりうるため送らなかった。数秒待って windows の道具と撮影で応答を確かめてから 1 回だけ再試行し、だめなら人間に確かめる";

/// resize: 見つからないか、要求を置けなかった (CLI。D-150)
pub const RESIZE_NOT_FOUND_HINT: &str = "窓の大きさは変えていない。その実行ファイル名 (と題名) の見えているウィンドウが無い (大きさの要求を置く前に消えた場合を含む)。`ai-cu windows` で名前と題名を確かめる";
/// resize: 見つからないか、要求を置けなかった (MCP。D-150)
const MCP_RESIZE_NOT_FOUND_HINT: &str = "窓の大きさは変えていない。その実行ファイル名 (と題名) の見えているウィンドウが無い (大きさの要求を置く前に消えた場合を含む)。windows の道具で名前と題名を確かめる";
/// resize: 要求を置いた後に窓が消えた (CLI。D-150)。D-065 の前置き (partial) の後に読まれる
pub const RESIZE_GONE_AFTER_REQUEST_HINT: &str = "大きさの要求は置いた。その後の読み直しで窓が消えた (閉じられたなど) ので、大きさが変わったかは確かめられない。同じ resize を打ち直さず、`ai-cu windows` で窓があるかと大きさ (rect) を確かめる";
/// resize: 要求を置いた後に窓が消えた (MCP。D-150)
const MCP_RESIZE_GONE_AFTER_REQUEST_HINT: &str = "大きさの要求は置いた。その後の読み直しで窓が消えた (閉じられたなど) ので、大きさが変わったかは確かめられない。同じ resize を打ち直さず、windows の道具で窓があるかと大きさ (rect) を確かめる";
/// resize: 対象が許可されていない (CLI と MCP で同じ文。D-150)
pub const RESIZE_DENIED_HINT: &str = "窓の大きさは変えていない。大きさを変えようとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える";
/// resize: 対象が無効 (CLI。D-150)
pub const RESIZE_DISABLED_HINT: &str = "窓の大きさは変えていない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、人も縁を掴めない状態なので変えなかった。`ai-cu windows` と撮影でダイアログを確かめ、どう答えるかは人間に聞く";
/// resize: 対象が無効 (MCP。D-150)
const MCP_RESIZE_DISABLED_HINT: &str = "窓の大きさは変えていない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、人も縁を掴めない状態なので変えなかった。windows の道具と撮影でダイアログを確かめ、どう答えるかは人間に聞く";
/// resize: 対象が前面で人が操作中 (CLI。D-150、D-172)
pub const RESIZE_USER_ACTIVE_HINT: &str = "窓の大きさは変えていない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので変えなかった。同じ操作列の ai-cu の入力の後に人の入力が無ければ断らない (別の呼び出しの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず resize だけを別の呼び出しで再試行する。直前の呼び出しから capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は数秒待って 1 回だけにし、だめなら人間に確かめる";
/// resize: 対象が前面で人が操作中 (MCP。D-073、D-150、D-172、D-186)。待つ時間は `status` の `retry_after_ms`
const MCP_RESIZE_USER_ACTIVE_HINT: &str = "窓の大きさは変えていない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので変えなかった。この MCP の ai-cu の入力 (前の呼び出しを含む) の後に人の入力が無ければ断らない (別のプロセスの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に人の入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず resize だけを別の呼び出しで再試行する。人の入力の後 capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は status の道具の retry_after_ms だけ待って 1 回だけにし、だめなら人間に確かめる";
/// resize: 最小化か最大化 (CLI と MCP で同じ文。コマンドの書き方を含まない。D-150)。次の手は reason で書き分ける
/// (最小化は restore、最大化は人間。D-182)
pub const RESIZE_WINDOW_STATE_HINT: &str = "窓の大きさは変えていない。対象は最小化か最大化されている (どちらかは error.reason)。resize は元に戻さない (元に戻すと前面が変わりうるため)。minimized なら restore で前面を変えずに戻してから、maximized なら人間に元に戻してもらってから 1 回だけ再試行する";
/// resize: logical の換算後が上限を超える (CLI と MCP で同じ文。コマンドの書き方を含まない。D-150)
pub const RESIZE_TOO_LARGE_HINT: &str = "窓の大きさは変えていない。logical の大きさを窓の画面の倍率で物理に換算すると 16384 を超える。論理の値を下げるか、物理 (logical なし) で指定する。倍率は窓を見つけた後に分かるので、この誤りは validate と dry_run では見えない";

/// pixel: 読む点に deny のウィンドウが見えている (CLI。D-146)
pub const PIXEL_SENSITIVE_HINT: &str = "何も読んでいない。読む点 (文の 1x1 の矩形) に、設定で拒否されたウィンドウ (error.detail の window。見えている部分は visible) が見えている。detail.visible にかからない点を選んで読み直す。そのウィンドウを動かす・閉じるのは人間に頼む。設定を緩めるよう頼まない";
/// pixel: 読む点に deny のウィンドウが見えている (MCP。D-146)。コマンドの書き方を含まないので CLI と同じ文
const MCP_PIXEL_SENSITIVE_HINT: &str = PIXEL_SENSITIVE_HINT;
/// pixel: 人が操作中 (CLI。D-146)
pub const PIXEL_USER_ACTIVE_HINT: &str = "何も読んでいない。人がマウスやキーボードを使っている最中 (ai-cu 自身の run の直後も含む)。数秒待って 1 回だけ再試行し、だめなら人間に確かめる";
/// pixel: 人が操作中 (MCP。D-073、D-146)。待つ時間は `status` の `retry_after_ms`
const MCP_PIXEL_USER_ACTIVE_HINT: &str = "何も読んでいない。人がマウスやキーボードを使っている最中 (ai-cu 自身の run の直後も含む)。status の道具の retry_after_ms だけ待って 1 回だけ再試行し、だめなら人間に確かめる";

/// ドラッグの途中でガードに断られた (CLI。D-132)。D-065 の前置き (「操作ごと打ち直さない」) の後に読まれる
pub const DRAG_GUARD_MIDWAY_HINT: &str = "途中まで送った。ドラッグの途中の点の下に許可された窓が無かった (または点がモニターの隙間かカーソルの動く範囲の外だった。error.reason。範囲の外なら範囲は error.detail.clip) ので、残りの点を送らず、押したボタンを離して止めた (断った点は error.detail.point)。窓を動かす drag (タイトルバーを掴むなど) なら、窓が途中まで動いていることがあるので `ai-cu windows` で rect を読み直す。窓はカーソルの後から動くので、1 歩を、掴んだ点から進む向きの窓の端までの距離の半分以下にする (`--steps` を増やし、`--duration-ms` も 1 歩 50 ms ほどに。操作列なら `steps` と `duration_ms`)。同じ始点と終点で送り直さず、読み直した rect から新しい始点で作る。窓の外へ運ぶ drag なら、途中の点と終点の下が許可された窓になる経路にするか、人間に頼む (設定は書き換えない)。組み直しは各点が同じガードを通すもので、ガードの回避ではない。組み直しは 1 回だけで、また断られたら繰り返さず人間に頼む";
/// ドラッグの途中でガードに断られた (MCP。D-132)
const MCP_DRAG_GUARD_MIDWAY_HINT: &str = "途中まで送った。ドラッグの途中の点の下に許可された窓が無かった (または点がモニターの隙間かカーソルの動く範囲の外だった。error.reason。範囲の外なら範囲は error.detail.clip) ので、残りの点を送らず、押したボタンを離して止めた (断った点は error.detail.point)。窓を動かす drag (タイトルバーを掴むなど) なら、窓が途中まで動いていることがあるので windows の道具で rect を読み直す。窓はカーソルの後から動くので、1 歩を、掴んだ点から進む向きの窓の端までの距離の半分以下にする (steps を増やし、duration_ms も 1 歩 50 ms ほどに)。同じ始点と終点で送り直さず、読み直した rect から新しい始点で作る。窓の外へ運ぶ drag なら、途中の点と終点の下が許可された窓になる経路にするか、人間に頼む (設定は書き換えない)。組み直しは各点が同じガードを通すもので、ガードの回避ではない。組み直しは 1 回だけで、また断られたら繰り返さず人間に頼む";
/// ドラッグの途中の点の下が target のアプリの窓でない (CLI。D-226)
pub const DRAG_TARGET_MIDWAY_HINT: &str = "途中まで送った。ドラッグの途中の点の下が、target で指定したアプリの窓ではなかった (今の窓は error.detail.window、断った点は error.detail.point) ので、残りの点を送らず、押したボタンを離して止めた。窓を動かす drag (タイトルバーを掴むなど) なら、窓が途中まで動いていることがあるので `ai-cu windows` で rect を読み直す。窓はカーソルの後から動くので、1 歩を、掴んだ点から進む向きの窓の端までの距離の半分以下にする (`--steps` を増やし、`--duration-ms` も 1 歩 50 ms ほどに。操作列なら `steps` と `duration_ms`)。同じ始点と終点で送り直さず、読み直した rect から新しい始点で作る。それ以外の drag なら、途中の点と終点の下がどれも target の窓になる経路にする。通すために target を外したり書き換えたりしない (別のアプリへ運ぶのが目的なら人間に確かめる)。組み直しは 1 回だけで、また断られたら繰り返さず人間に頼む";
/// ドラッグの途中の点の下が target のアプリの窓でない (MCP。D-226)
const MCP_DRAG_TARGET_MIDWAY_HINT: &str = "途中まで送った。ドラッグの途中の点の下が、target で指定したアプリの窓ではなかった (今の窓は error.detail.window、断った点は error.detail.point) ので、残りの点を送らず、押したボタンを離して止めた。窓を動かす drag (タイトルバーを掴むなど) なら、窓が途中まで動いていることがあるので windows の道具 で rect を読み直す。窓はカーソルの後から動くので、1 歩を、掴んだ点から進む向きの窓の端までの距離の半分以下にする (steps を増やし、duration_ms も 1 歩 50 ms ほどに)。同じ始点と終点で送り直さず、読み直した rect から新しい始点で作る。それ以外の drag なら、途中の点と終点の下がどれも target の窓になる経路にする。通すために target を外したり書き換えたりしない (別のアプリへ運ぶのが目的なら人間に確かめる)。組み直しは 1 回だけで、また断られたら繰り返さず人間に頼む";
/// drag の離す直前のキーを送る前に断られた (CLI。D-239)
pub const DRAG_KEYS_MIDWAY_HINT: &str = "途中まで送った。drag の離す前のキー (keys_before_release) は、error.message の理由で送らず、押したボタンは終点で離した。キーで引きを取り消すつもりだったなら、取り消されずにドロップとして働いた可能性がある。まず `ai-cu shot` か `ai-cu find` で今の状態を確かめる。error.code が foreground_guard なら、前面の窓 (error.detail.window) が理由なので、`ai-cu focus` で対象を前面にしてから、読み直した座標で 1 回だけやり直す (target を書いていれば、通すために target を外したり書き換えたりしない)。policy_denied なら、前面のフォーカスがパスワード欄なので、focus ややり直しでは変わらない。error.fix を人間にそのまま伝え、設定は書き換えない。os_error (判定の時間切れなど) なら、1 秒ほど待ち、状態と座標を読み直してから 1 回だけやり直す。同じ理由で断られたら繰り返さず人間に伝える";
/// drag の離す直前のキーを送る前に断られた (MCP。D-239)
const MCP_DRAG_KEYS_MIDWAY_HINT: &str = "途中まで送った。drag の離す前のキー (keys_before_release) は、error.message の理由で送らず、押したボタンは終点で離した。キーで引きを取り消すつもりだったなら、取り消されずにドロップとして働いた可能性がある。まず shot か find の道具で今の状態を確かめる。error.code が foreground_guard なら、前面の窓 (error.detail.window) が理由なので、focus の道具で対象を前面にしてから、読み直した座標で 1 回だけやり直す (target を書いていれば、通すために target を外したり書き換えたりしない)。policy_denied なら、前面のフォーカスがパスワード欄なので、focus ややり直しでは変わらない。error.fix を人間にそのまま伝え、設定は書き換えない。os_error (判定の時間切れなど) なら、1 秒ほど待ち、状態と座標を読み直してから 1 回だけやり直す。同じ理由で断られたら繰り返さず人間に伝える";

/// `Hint::DragKeysMidway` の文 (CLI と MCP) の、ボタンの離しの句。`drag_keys_release_dropped_hint` が替える (D-268)
const DRAG_KEYS_RELEASED: &str = "押したボタンは終点で離した";

/// drag の離す直前のキーがパスワード欄 (4) か判定の時間切れ (8) で断られ、前面が管理者権限の窓 (D-268)。
/// `Hint::DragKeysMidway` の文の離しの句だけを、届いていないことがあると言う形に替える。`Hint` の variant にせず
/// 置き換えで作るのは、長い案内の文を二重に持つと、片方だけ直されるため (句がちょうど 1 回あることはテストで固定する)
pub fn drag_keys_release_dropped_hint(surface: Surface) -> String {
    hint(Hint::DragKeysMidway, surface).replace(
        DRAG_KEYS_RELEASED,
        "押したボタンを離す入力は終点で送ったが、前面が管理者権限の窓なので届いていないことがある (人間に別の窓を前面にして、マウスの同じボタンを 1 回押して離してもらう)",
    )
}

/// 操作の途中で前面が別のプロセスに変わった (CLI。D-100)
pub const TARGET_CHANGED_HINT: &str = "途中まで送った。入力の途中で前面が別のアプリの窓に変わったので、残りを送らずに止めた (変わった後の窓は error.detail.window、最初の窓の pid は error.detail.pinned_pid)。どこまで入ったかを画面で確かめ、`ai-cu focus` で対象を前面にしてから残りだけを送る。操作ごと送り直すと二重に入る";
/// 操作の途中で前面が別のプロセスに変わった (MCP。D-100)
const MCP_TARGET_CHANGED_HINT: &str = "途中まで送った。入力の途中で前面が別のアプリの窓に変わったので、残りを送らずに止めた (変わった後の窓は error.detail.window、最初の窓の pid は error.detail.pinned_pid)。どこまで入ったかを画面で確かめ、focus の道具で対象を前面にしてから残りだけを送る (run なら先頭に focus)。操作ごと送り直すと二重に入る";

/// key_down で押したままの間に前面が別のプロセスに変わった (CLI。D-189)。「残りだけを送る」とは言わない
/// (残りだけでは key_up が対にならない。続け方は hint の頭の `HELD_KEYS_RELEASED_NOTE` の一文)。キーを離したかは
/// 頭の一文だけが言う (2 か所で言うと、断りと離しの間に前面が替わったとき食い違う。D-268)
pub const TARGET_CHANGED_HELD_HINT: &str = "途中まで送った。キーを押したままの間 (key_down から key_up まで) に前面が別のアプリの窓に変わったので、残りを送らずに止めた (変わった後の窓は error.detail.window、押した窓の pid は error.detail.pinned_pid)。どこまで入ったかを画面で確かめ、`ai-cu focus` で対象を前面にしてから、先頭の一文のとおり残りの操作の先頭に key_down を足して送る。操作ごと送り直すと二重に入る";
/// key_down で押したままの間に前面が別のプロセスに変わった (MCP。D-189)
const MCP_TARGET_CHANGED_HELD_HINT: &str = "途中まで送った。キーを押したままの間 (key_down から key_up まで) に前面が別のアプリの窓に変わったので、残りを送らずに止めた (変わった後の窓は error.detail.window、押した窓の pid は error.detail.pinned_pid)。どこまで入ったかを画面で確かめ、focus の道具で対象を前面にしてから、先頭の一文のとおり残りの操作の先頭に key_down を足して送る (run なら focus、key_down、残りの順)。操作ごと送り直すと二重に入る";

/// 入力の届く先が target と違う (7、`target_mismatch`。CLI。D-226)
pub const TARGET_MISMATCH_HINT: &str = "入力の届く先が target で指定したアプリの窓と違うので、この入力は送っていない。error.detail.window が今の届く先。キーなら `ai-cu focus` で対象を前面にしてから送る。マウスなら `ai-cu windows` で対象が前面かを確かめ、要れば focus し、点を `ai-cu find` の center か対象の rect の中から取り直す。通すために target を外したり書き換えたりしない";
/// 入力の届く先が target と違う (7、`target_mismatch`。MCP。D-226)
const MCP_TARGET_MISMATCH_HINT: &str = "入力の届く先が target で指定したアプリの窓と違うので、この入力は送っていない。error.detail.window が今の届く先。キーなら focus の道具で対象を前面にしてから送る (run なら先頭に focus)。マウスなら windows の道具で対象が前面かを確かめ、要れば focus し、点を find の center か対象の rect の中から取り直す。通すために target を外したり書き換えたりしない";
/// key_down で押したままの間に止まった (理由を問わない) ときの、hint の頭の一文の後半 (D-189)。
/// 前半の離したキーの名前は `held_keys_released_note` が組む
pub const HELD_KEYS_RELEASED_NOTE: &str = "続けるなら、残りの操作の先頭に key_down を足して送る (実行済みの操作は送り直さない。残りだけでは key_up が対にならない)。";

/// 残りの操作に key_repeat があるときに `HELD_KEYS_RELEASED_NOTE` の後ろに足す一文 (D-256)。無いと、案内どおりに
/// key_down を足して打ったとき、押下が 1 回多くなる
pub const KEY_REPEAT_LEFT_NOTE: &str = "残りに key_repeat があるので、足す key_down の押下も 1 回と数え、同じキーの、key_up より前にある最初の key_repeat の残りの回数を 1 減らす (1 なら省く。key_up より前に無ければ減らさない)。";

/// key_down で押したままの間に止まったときに hint の頭 (実行済みの一文の前) に置く一文 (D-189)。
/// `names` は後始末で離す入力を送ったキーの名前 (進み具合の `released_keys` と同じ)。呼ばれ方に依らない文。
/// `key_repeat_left` は、残りの操作 (失敗した操作を含む) に key_repeat があるか。真なら回数の数え方の一文を足す (D-256)。
/// `release_may_be_dropped` は、後始末の離しを送る直前の前面が管理者権限の窓だったか。真なら離しも捨てられうるので、
/// 離したとは言わず、人に離してもらう形にする (D-265、D-268)
pub fn held_keys_released_note(
    names: &[String],
    key_repeat_left: bool,
    release_may_be_dropped: bool,
) -> String {
    let names = names.join(", ");
    let released = if release_may_be_dropped {
        format!(
            "前面が管理者権限の窓で、後始末で離す入力を送ったが、届いていないことがある: {names}。人間に別の窓を前面にしてもらい、そのキーを 1 回押して離してもらう"
        )
    } else {
        format!("後始末で離した: {names}")
    };
    format!(
        "押したままは途切れた ({released})。{HELD_KEYS_RELEASED_NOTE}{}",
        if key_repeat_left {
            KEY_REPEAT_LEFT_NOTE
        } else {
            ""
        }
    )
}

/// 予告の間に人の入力が続き、上限まで静かにならなかった (CLI。D-093、D-184)
pub const LEAD_USER_ACTIVE_HINT: &str = "何も送っていない。予告の間 (画面の縁に枠を出してから動かすまで) に人のマウスかキーボードの入力が続き、上限 (indicator.lead_max_ms) まで静かにならなかったので止めた。人が離れてから 1 回だけやり直し、続くなら人間に確かめる";
/// 予告の間に人の入力が続き、上限まで静かにならなかった (MCP。D-093、D-184)。待つ時間は `status` の `retry_after_ms`
const MCP_LEAD_USER_ACTIVE_HINT: &str = "何も送っていない。予告の間 (画面の縁に枠を出してから動かすまで) に人のマウスかキーボードの入力が続き、上限 (indicator.lead_max_ms) まで静かにならなかったので止めた。status の道具の retry_after_ms だけ待って 1 回だけやり直し、だめなら人間に確かめる";

/// フォーカスがパスワード欄 (CLI。D-090)
pub const PASSWORD_FIELD_HINT: &str = "何も送っていない。キーと文字の届く先 (フォーカス) がパスワード欄なので断った。パスワードは AI が打たず、人間に打ってもらう。Enter や Tab などのキーもこの欄では断るので、送信やフォーカスの移動はボタンや別の要素をクリックして行う (位置は `ai-cu find` で確かめる)。打たせてよいなら、人間が設定の general.password_input を true にする (error.fix の文をそのまま人間に伝える。設定は自分で書き換えない)";
/// フォーカスの要素を確かめる間に前面のウィンドウが変わった (CLI。D-090)
pub const FOREGROUND_CHANGED_HINT: &str = "何も送っていない。フォーカスの要素を確かめる間に前面のウィンドウが変わった (変わった後の窓は error.detail)。`ai-cu windows` や `ai-cu find` で前面とフォーカスを確かめ、必要なら `ai-cu focus` で対象を前面にしてから送り直す";
const MCP_PASSWORD_FIELD_HINT: &str = "何も送っていない。キーと文字の届く先 (フォーカス) がパスワード欄なので断った。パスワードは AI が打たず、人間に打ってもらう。Enter や Tab などのキーもこの欄では断るので、送信やフォーカスの移動はボタンや別の要素を click して行う (位置は find の道具で確かめる)。打たせてよいなら、人間が設定の general.password_input を true にする (error.fix の文をそのまま人間に伝える。設定は自分で書き換えない)";
/// 右クリックかドロップの点がパスワード欄 (CLI。D-149)
pub const PASSWORD_FIELD_MOUSE_HINT: &str = "何も押していない (この操作のボタンの押下から先は何も送っていない)。右クリックかドロップの点 (error.detail.point) の下がパスワードの要素なので断った (右クリックの貼り付けやドロップで、パスワード欄に文字が入りうる)。パスワードは AI が入れず、人間に入れてもらう。左クリックは断らないので、フォーカスの移動や送信のボタンは左クリックで行う (位置は `ai-cu find` で確かめる)。入れさせてよいなら、人間が設定の general.password_input を true にする (error.fix の文をそのまま人間に伝える。設定は自分で書き換えない)";
/// 右クリックかドロップの点がパスワード欄 (MCP。D-149)
const MCP_PASSWORD_FIELD_MOUSE_HINT: &str = "何も押していない (この操作のボタンの押下から先は何も送っていない)。右クリックかドロップの点 (error.detail.point) の下がパスワードの要素なので断った (右クリックの貼り付けやドロップで、パスワード欄に文字が入りうる)。パスワードは AI が入れず、人間に入れてもらう。左クリックは断らないので、フォーカスの移動や送信のボタンは左クリックの click で行う (位置は find の道具で確かめる)。入れさせてよいなら、人間が設定の general.password_input を true にする (error.fix の文をそのまま人間に伝える。設定は自分で書き換えない)";
const MCP_FOREGROUND_CHANGED_HINT: &str = "何も送っていない。フォーカスの要素を確かめる間に前面のウィンドウが変わった (変わった後の窓は error.detail)。windows や find の道具で前面とフォーカスを確かめ、必要なら focus の道具で対象を前面にしてから送り直す (run なら先頭に focus)";

/// 押されたままのキーとボタン (D-066)。CLI の文。MCP は再試行の前に `status` を読む文 (`MCP_KEYS_HELD_HINT`。D-073)
pub const KEYS_HELD_HINT: &str = "何も送っていない。キー (Shift、Ctrl、Alt、Win) かマウスのボタンが押されたままなので、入力に混ざらないよう断った (どれかは error.detail)。人が操作中なら数秒待って 1 回だけ再試行する。続くなら、キーが押されたままになっていないか人間に確かめてもらう。代わりに離す操作を送らない";
/// 押されたままのキーの MCP の再試行の手順 (D-073)。10 の `keys_held` の MCP の次の手と、`status` の `note` が共有する
pub const MCP_KEYS_HELD_RETRY: &str = "少し後に status の道具の keys_held を読み直し、空になってから 1 回だけ再試行する。空にならなければ、キーが押されたままになっていないか人間に確かめてもらう";

/// MCP の失敗の結果に、撮った mcp:inline の画像を入れたときに hint の末尾に足す文 (D-136)。
/// 失敗の結果 (isError) の image を捨てるクライアントがあるので、届かない恐れと回り道を伝える。
/// run の途中の撮影、on_error の 1 枚、一手ずつの道具の shot.on_error (D-158) で付くので、道具を問わない文にする
pub const MCP_INLINE_IMAGE_ON_FAILURE_NOTE: &str = "撮った mcp:inline の画像は結果の image に入れたが、失敗の結果 (isError) では image を捨てるクライアントがある (Claude Code など)。見えていなければ、その画像は戻らない。撮り直せない画面は、撮影の path (一手ずつなら shot.path) にファイルの保存先を書くか、失敗しうる操作の前で run を分ける";

/// focus: 前面は ai-cu を起動した側なのに断られた (CLI)
pub const FOCUS_HOST_FRONT_HINT: &str = "何も送っていない。前面は ai-cu を起動した側 (エージェント、シェル、端末) だが、Windows が前面の切り替えを断った (この ai-cu には前面化の権利が無い。起動の後に人が操作した、など)。繰り返さず、人間に対象を前面に出してもらう。タスクバーや Alt+Tab、他のツールで前面にしようとしない";
/// focus: 断られ、前面を確かめられない (CLI)
pub const FOCUS_REFUSED_UNKNOWN_HINT: &str = "何も送っていない。Windows が前面の切り替えを断った (前面のウィンドウを確かめられない)。繰り返さず、人間に対象を前面に出してもらう。タスクバーや Alt+Tab、他のツールで前面にしようとしない";
/// 起動した側を特定できない (CLI)
pub const HOST_UNKNOWN_HINT: &str = "何も送っていない。ai-cu を起動した側のプロセスを特定できないので、実入力をすべて止めている。focus や再試行では変わらない。読むだけのコマンド (windows、shot、pixel、find、tree、text) は使える。人間に ai-cu の起動のしかたを確かめてもらう";
/// windows: 一覧が空で、許可済みのプロセスの窓が隠れている (CLI。D-074。名前の違う窓の文は D-179)
pub const WINDOWS_HIDDEN_ALLOWED_HINT: &str = "許可されたアプリの見えるウィンドウが無い。hidden_allowed のプロセスは動いているが、ウィンドウが隠れている (タスクトレイ、非表示、別の仮想デスクトップ)。ただし hidden_allowed に出るのは allow.processes の名前のプロセスだけで、見えている窓の持ち主の実行ファイル名が allow.processes の名前と違う (exe を写して名前を変えた、など) と、その窓は一覧に出ず other_windows に数えられる。起動した直後なら ai-cu wait-for で出るのを待ち、変わらなければ人間にウィンドウを出してもらう。隠れた窓 (見えないか cloaked) の題名とクラスは ai-cu windows --include-hidden で読める。見えているが題名の無い窓やツールウィンドウは出ない";
/// windows: 一覧が空で、隠れた許可済みのプロセスも無い (CLI。D-074。名前の違う窓の文は D-179)
pub const WINDOWS_EMPTY_HINT: &str = "許可されたアプリの見えるウィンドウが無い。対象が許可 (allow.processes、クラスの規則) に無い (ai-cu config show で確かめ、足すのは人間に頼む) か、まだ起動していない (ai-cu wait-for で出るのを待つ)。見えている窓の持ち主の実行ファイル名が allow.processes の名前と違う (exe を写して名前を変えた、など) と、その窓は一覧に出ず other_windows に数えられる。ウィンドウを持たないプロセスは hidden_allowed に出ない";
/// windows: 許可済みのプロセスの窓が cloaked で一覧に出ない (CLI。D-257)
pub const WINDOWS_CLOAKED_HINT: &str = "cloaked_allowed のプロセスは動いているが、一覧に出ない窓がある。窓は別の仮想デスクトップにあるなどで、画面に出ていない (cloaked)。アプリが落ちた、窓が閉じたと決めない。どの窓かは ai-cu windows --include-hidden で読める (hidden_windows の state が cloaked のもの)。その窓を使うなら、人間に、窓のあるデスクトップへ切り替えるか、窓を今のデスクトップへ移してもらう";

const MCP_MOUSE_GUARD_HINT: &str = "何も送っていない。クリックする点の下に、許可されていないウィンドウ (タスクバーや別のアプリ) がある。先に focus の道具で対象を前面にし (run なら先頭に focus)、windows の道具の rect の中の点を使う。focus が focus_failed なら、繰り返さず人間に前面に出してもらう";
const MCP_KEYBOARD_GUARD_HINT: &str = "何も送っていない。キーと文字は前面のウィンドウに届くが、前面が許可されたウィンドウではない。先に focus の道具で対象を前面にしてから送る (run なら先頭に focus)。focus が focus_failed なら、繰り返さず人間に前面に出してもらう";
const MCP_HOST_WINDOW_HINT: &str = "何も送っていない。届く先が ai-cu を起動した側 (エージェント、シェル、端末) のウィンドウなので、設定にかかわらず送らない。focus の道具で対象を前面にするのを 1 回だけ試し、focus_failed なら繰り返さず人間に前面に出してもらう";
const MCP_CAPTURE_OCCLUDED_HINT: &str = "何も撮っていない。対象のウィンドウの一部が別のウィンドウ (error.detail の window。見えている部分は visible) に隠れていて、矩形で撮るとそのウィンドウの中身が写り込む。中身を読むだけなら find と text の道具で足りる (隠れていても読める)。画像が要るなら focus の道具を 1 回試し、focus_failed なら人間に前面に出してもらう。focus が通っても同じ foreground_guard が続くなら、繰り返さず find と text で読み、画像が要るならその窓を片付けてもらうよう人間に頼む";
/// 覆う窓が、日本語入力の予測や変換の候補の窓とみられる (MCP。D-250)。見分け (`run::is_ime_candidate_window`) は
/// 名前とクラスだけの推定なので断定しない。`region` は同じ `window` の指定に足すものだけを勧める (region の中の
/// 隠れを見る。D-178)。`enter` と `esc` は前面の窓に届くので、自分が対象に打った変換のときだけ勧める
const MCP_CAPTURE_OCCLUDED_IME_HINT: &str = "何も撮っていない。対象のウィンドウに、日本語入力 (IME) の予測や変換の候補の窓とみられる窓 (error.detail の window。見えている部分は visible) が重なっている。変換を続けたまま撮るなら、同じ window の指定に、visible にかからない region (画面の座標。窓の中に収める) を足して撮る。中身を読むだけなら find と text の道具で足りる。窓の全体が要るときの手は、だれの変換かで違う。自分が対象に打った変換なら、key の enter で確定するか esc で取り消し、候補が消えてから撮る (入力欄の中身が変わる。対象が前面なら focus では消えない)。自分が打った変換でなければ、enter も esc も送らない (人の打ちかけの文字を確定するか消してしまう)。対象が前面でなければ focus の道具を 1 回試し、それでも続くなら、繰り返さず、その窓を片付けてもらうよう人間に頼む";
/// 撮る矩形に、設定で拒否されたウィンドウが見えている (MCP。D-077)
const MCP_CAPTURE_SENSITIVE_HINT: &str = "何も撮っていない。撮る矩形に、設定で拒否されたウィンドウ (error.detail の window。見えている部分は visible) が見えている。region (と全画面) なら、そのウィンドウにかからないよう region を狭めるか、window で対象のウィンドウだけを撮る。window で撮っていて対象の手前に重なっているなら、先に focus の道具で対象を前面にしてから撮る (focus は 1 回だけ。focus_failed なら繰り返さない)。中身を読むだけなら find と text の道具で足りる。そのウィンドウを閉じる・動かすのは人間に頼む。設定を緩めるよう頼まない";
const MCP_HOST_UNKNOWN_HINT: &str = "何も送っていない。ai-cu を起動した側のプロセスを特定できないので、実入力をすべて止めている。focus や再試行では変わらない。読むだけの道具 (windows、shot、pixel、find、tree、text、status) は使える。人間に ai-cu の起動のしかたを確かめてもらう";
const MCP_FOCUS_NOT_FOUND_HINT: &str = "何も送っていない。その実行ファイル名 (と題名) の見えているウィンドウが無い。windows の道具で名前と題名を確かめる。起動した直後なら数秒待って windows を見直す";
const MCP_FOCUS_REFUSED_HINT: &str = "何も送っていない。前面 (キーの届く窓) が別のアプリ (前面のプロセスは message と error.detail にある) なので、Windows が前面の切り替えを断った (人が使っている、または前面のまま置かれている。対象の窓が一番手前に見えていても前面とは限らない)。focus を繰り返さず、人間に対象の窓を 1 回クリックしてもらい、wait_for の道具に foreground: true を付けて、対象が前面になるのを待ってから続ける (時間切れなら同じ条件で待ち直してよい)。人が端末に戻るだけでもよければ、or_host: true も付ける (waited[].front が host なら、数秒空けて focus を 1 回だけやり直す)。タスクバー、Alt+Tab、click、他のツールで前面にしようとしない";
/// 前面が端末のアプリ (ホストでない) で断られた (MCP。D-159)。判定はプロセス名だけなので、
/// 起こし直しの手を先に置き、従来の人に 1 回クリックしてもらう手と D-156 の句を残す
const MCP_FOCUS_REFUSED_CONSOLE_HINT: &str = "何も送っていない。前面 (キーの届く窓) は端末のアプリ (前面のプロセスは message と error.detail にある) で、ai-cu を起動した側としては見つかっていない (人が使っている、または前面のまま置かれている。対象の窓が一番手前に見えていても前面とは限らない)。対象がコンソールのアプリなら、Windows の既定のターミナルが対象自身のコンソールの窓を開き、それが前面を取ったことがある。対象を起動し直せるなら、新しいコンソールを作らせずに起動する (PowerShell なら Start-Process -NoNewWindow)。そうでなければ focus を繰り返さず、人間に対象の窓を 1 回クリックしてもらい、wait_for の道具に foreground: true を付けて、対象が前面になるのを待ってから続ける (時間切れなら同じ条件で待ち直してよい)。タスクバー、Alt+Tab、click、他のツールで前面にしようとしない";
/// focus: 前面が対象と同じアプリの別の窓で断られた (MCP。D-259)。待ちは `hwnd` で名指させる (process だけだと、
/// 前面に近い順の最初の一致がその別の窓になり、すぐ満たされる)
const MCP_FOCUS_REFUSED_SAME_APP_HINT: &str = "何も送っていない。前面 (キーの届く窓) が対象と同じアプリの別の窓なので、Windows が前面の切り替えを断った (人が使っているとは限らない。どの窓かは error.detail の foreground_hwnd と foreground_pid を windows の道具の結果と比べる)。focus を繰り返さず、人間に対象の窓を 1 回クリックしてもらい、wait_for の道具に foreground: true と対象の hwnd を付けて、対象が前面になるのを待ってから続ける (process だけだと、今の前面の窓ですぐ満たされることがある。時間切れなら同じ条件で待ち直してよい)。人が端末に戻るだけでもよければ、or_host: true も付ける (waited[].front が host なら、数秒空けて focus を 1 回だけやり直す)。タスクバー、Alt+Tab、click、他のツールで前面にしようとしない";
const MCP_FOCUS_HOST_FRONT_HINT: &str = "何も送っていない。前面はあなたの端末なのに、Windows が前面の切り替えを断った (前面化の補助プロセスを試したかと、その結果は error.detail の helper と helper_result にある)。focus を繰り返さず、人間に対象のウィンドウを前面に出してもらい (クリックでよい)、wait_for の道具に foreground: true を付けて、対象が前面になるのを待ってから続ける (時間切れなら同じ条件で待ち直してよい)。タスクバー、Alt+Tab、click、他のツールで前面にしようとしない。find と text は前面でなくても読める";
const MCP_FOCUS_REFUSED_UNKNOWN_HINT: &str = "何も送っていない。Windows が前面の切り替えを断った (前面のウィンドウを確かめられない)。focus を繰り返さず、人間に対象を前面に出してもらい、wait_for の道具に foreground: true を付けて、対象が前面になるのを待ってから続ける (時間切れなら同じ条件で待ち直してよい)。タスクバー、Alt+Tab、click、他のツールで前面にしようとしない";
const MCP_CLOSE_NOT_FOUND_HINT: &str = "何も閉じていない。その実行ファイル名と題名の見えているウィンドウが無い (もう閉じている場合を含む)。windows の道具で名前と題名を確かめる";
/// 押されたままのキー (MCP。D-073)。`KEYS_HELD_HINT` の再試行の部分を `MCP_KEYS_HELD_RETRY` に替えた文
/// (`concat!` は const を参照できないので文字列で書き、テストで `MCP_KEYS_HELD_RETRY` を含むことを見る)
const MCP_KEYS_HELD_HINT: &str = "何も送っていない。キー (Shift、Ctrl、Alt、Win) かマウスのボタンが押されたままなので、入力に混ざらないよう断った (どれかは error.detail)。少し後に status の道具の keys_held を読み直し、空になってから 1 回だけ再試行する。空にならなければ、キーが押されたままになっていないか人間に確かめてもらう。代わりに離す操作を送らない";
/// focus: 人が操作中 (MCP。D-073)。待つ時間は `status` の `retry_after_ms`
const MCP_FOCUS_USER_ACTIVE_HINT: &str = "何も送っていない。人がマウスやキーボードを使っている最中なので、対象を前面にしなかった (ai-cu 自身の run の直後も含む)。status の道具の retry_after_ms だけ待って 1 回だけ再試行し、だめなら人間に確かめる";
/// close: 対象が前面で人が操作中 (MCP。D-073、D-172、D-186)
const MCP_CLOSE_USER_ACTIVE_HINT: &str = "何も閉じていない。対象のウィンドウが前面にあり、人がマウスやキーボードを使っている最中なので閉じなかった。この MCP の ai-cu の入力 (前の呼び出しを含む) の後に人の入力が無ければ断らない (別のプロセスの ai-cu の入力は人の操作に数える。最初の入力の前 capture.min_idle_ms の内に人の入力があった実行と、途中で人の入力を見た実行では断る)。操作列の途中の 10 なら、入力を打ち直さず close だけを別の呼び出しで再試行する。人の入力の後 capture.min_idle_ms (既定 3 秒) の内に始める操作列は、呼び出しの前に待つか先頭に wait を置く。再試行は status の道具の retry_after_ms だけ待って 1 回だけにし、だめなら人間に確かめる";
/// 10 の既定 (MCP。D-073)
const MCP_USER_ACTIVE_HINT: &str = "何もしていない (shot は撮らず、focus は前面にしていない)。人がマウスやキーボードを使っている最中 (ai-cu 自身の run の直後も含む)。status の道具の retry_after_ms だけ待って 1 回だけ再試行し、だめなら人間に確かめる";
const MCP_CLOSE_DISABLED_HINT: &str = "何も閉じていない。対象のウィンドウは無効 (多くはダイアログ (保存の確認など) を開いている) で、閉じるボタンが押せない状態なので閉じなかった。windows の道具と撮影でダイアログを確かめ、どう答えるかは人間に聞く";

/// 状況に合わせた次の手。
pub fn hint(kind: Hint, surface: Surface) -> &'static str {
    let mcp = surface == Surface::Mcp;
    match kind {
        Hint::MouseGuard if mcp => MCP_MOUSE_GUARD_HINT,
        Hint::MouseGuard => MOUSE_GUARD_HINT,
        Hint::KeyboardGuard if mcp => MCP_KEYBOARD_GUARD_HINT,
        Hint::KeyboardGuard => KEYBOARD_GUARD_HINT,
        Hint::Elevated => ELEVATED_HINT,
        Hint::ElevatedFront => ELEVATED_FRONT_HINT,
        Hint::ElevatedFrontMidway => ELEVATED_FRONT_MIDWAY_HINT,
        Hint::SelfWindow => SELF_WINDOW_HINT,
        Hint::HostWindow if mcp => MCP_HOST_WINDOW_HINT,
        Hint::HostWindow => HOST_WINDOW_HINT,
        Hint::HostCapture => HOST_CAPTURE_HINT,
        Hint::CaptureOccluded if mcp => MCP_CAPTURE_OCCLUDED_HINT,
        Hint::CaptureOccluded => CAPTURE_OCCLUDED_HINT,
        Hint::CaptureOccludedIme if mcp => MCP_CAPTURE_OCCLUDED_IME_HINT,
        // CLI の隠れの文は変えない (D-135)。IME の回の手は手引きと docs/reference/ で伝える (D-250)
        Hint::CaptureOccludedIme => CAPTURE_OCCLUDED_HINT,
        Hint::CaptureSensitive if mcp => MCP_CAPTURE_SENSITIVE_HINT,
        Hint::CaptureSensitive => CAPTURE_SENSITIVE_HINT,
        Hint::HostUnknown if mcp => MCP_HOST_UNKNOWN_HINT,
        Hint::HostUnknown => HOST_UNKNOWN_HINT,
        Hint::FocusNotFound if mcp => MCP_FOCUS_NOT_FOUND_HINT,
        Hint::FocusNotFound => FOCUS_NOT_FOUND_HINT,
        Hint::FocusMinimized => FOCUS_MINIMIZED_HINT,
        Hint::FocusRefused if mcp => MCP_FOCUS_REFUSED_HINT,
        Hint::FocusRefused => FOCUS_REFUSED_HINT,
        Hint::FocusRefusedConsole if mcp => MCP_FOCUS_REFUSED_CONSOLE_HINT,
        Hint::FocusRefusedConsole => FOCUS_REFUSED_HINT,
        Hint::FocusRefusedSameApp if mcp => MCP_FOCUS_REFUSED_SAME_APP_HINT,
        Hint::FocusRefusedSameApp => FOCUS_REFUSED_HINT,
        Hint::FocusHostFront if mcp => MCP_FOCUS_HOST_FRONT_HINT,
        Hint::FocusHostFront => FOCUS_HOST_FRONT_HINT,
        Hint::FocusRefusedUnknown if mcp => MCP_FOCUS_REFUSED_UNKNOWN_HINT,
        Hint::FocusRefusedUnknown => FOCUS_REFUSED_UNKNOWN_HINT,
        Hint::FocusDenied => FOCUS_DENIED_HINT,
        Hint::FocusUserActive if mcp => MCP_FOCUS_USER_ACTIVE_HINT,
        Hint::FocusUserActive => FOCUS_USER_ACTIVE_HINT,
        Hint::CloseNotFound if mcp => MCP_CLOSE_NOT_FOUND_HINT,
        Hint::CloseNotFound => CLOSE_NOT_FOUND_HINT,
        Hint::CloseDenied => CLOSE_DENIED_HINT,
        Hint::CloseUserActive if mcp => MCP_CLOSE_USER_ACTIVE_HINT,
        Hint::CloseUserActive => CLOSE_USER_ACTIVE_HINT,
        Hint::CloseDisabled if mcp => MCP_CLOSE_DISABLED_HINT,
        Hint::CloseDisabled => CLOSE_DISABLED_HINT,
        Hint::KeysHeld if mcp => MCP_KEYS_HELD_HINT,
        Hint::KeysHeld => KEYS_HELD_HINT,
        Hint::WindowsHiddenAllowed if mcp => {
            "許可されたアプリの見えるウィンドウが無い。hidden_allowed のプロセスは動いているが、ウィンドウが隠れている (タスクトレイ、非表示、別の仮想デスクトップ)。ただし hidden_allowed に出るのは allow.processes の名前のプロセスだけで、見えている窓の持ち主の実行ファイル名が allow.processes の名前と違う (exe を写して名前を変えた、など) と、その窓は一覧に出ず other_windows に数えられる。起動した直後なら wait_for で出るのを待ち、変わらなければ人間にウィンドウを出してもらう。隠れた窓 (見えないか cloaked) の題名とクラスは windows の include_hidden: true で読める。見えているが題名の無い窓やツールウィンドウは出ない"
        }
        Hint::WindowsHiddenAllowed => WINDOWS_HIDDEN_ALLOWED_HINT,
        Hint::WindowsEmpty if mcp => {
            "許可されたアプリの見えるウィンドウが無い。対象が許可 (allow.processes、クラスの規則) に無い (config で確かめ、足すのは人間に頼む) か、まだ起動していない (wait_for で出るのを待つ)。見えている窓の持ち主の実行ファイル名が allow.processes の名前と違う (exe を写して名前を変えた、など) と、その窓は一覧に出ず other_windows に数えられる。ウィンドウを持たないプロセスは hidden_allowed に出ない"
        }
        Hint::WindowsEmpty => WINDOWS_EMPTY_HINT,
        Hint::WindowsCloaked if mcp => {
            "cloaked_allowed のプロセスは動いているが、一覧に出ない窓がある。窓は別の仮想デスクトップにあるなどで、画面に出ていない (cloaked)。アプリが落ちた、窓が閉じたと決めない。どの窓かは windows の include_hidden: true で読める (hidden_windows の state が cloaked のもの)。その窓を使うなら、人間に、窓のあるデスクトップへ切り替えるか、窓を今のデスクトップへ移してもらう"
        }
        Hint::WindowsCloaked => WINDOWS_CLOAKED_HINT,
        // コマンド名を含まない文なので、CLI と MCP で同じ (D-081)
        Hint::ScreenWait => SCREEN_WAIT_HINT,
        Hint::PasswordField if mcp => MCP_PASSWORD_FIELD_HINT,
        Hint::PasswordField => PASSWORD_FIELD_HINT,
        Hint::ForegroundChanged if mcp => MCP_FOREGROUND_CHANGED_HINT,
        Hint::ForegroundChanged => FOREGROUND_CHANGED_HINT,
        Hint::PasswordFieldMouse if mcp => MCP_PASSWORD_FIELD_MOUSE_HINT,
        Hint::PasswordFieldMouse => PASSWORD_FIELD_MOUSE_HINT,
        Hint::LeadUserActive if mcp => MCP_LEAD_USER_ACTIVE_HINT,
        Hint::LeadUserActive => LEAD_USER_ACTIVE_HINT,
        Hint::TargetChanged if mcp => MCP_TARGET_CHANGED_HINT,
        Hint::TargetChanged => TARGET_CHANGED_HINT,
        Hint::TargetChangedHeld if mcp => MCP_TARGET_CHANGED_HELD_HINT,
        Hint::TargetChangedHeld => TARGET_CHANGED_HELD_HINT,
        Hint::TargetMismatch if mcp => MCP_TARGET_MISMATCH_HINT,
        Hint::TargetMismatch => TARGET_MISMATCH_HINT,
        Hint::DragGuardMidway if mcp => MCP_DRAG_GUARD_MIDWAY_HINT,
        Hint::DragGuardMidway => DRAG_GUARD_MIDWAY_HINT,
        Hint::DragTargetMidway if mcp => MCP_DRAG_TARGET_MIDWAY_HINT,
        Hint::DragTargetMidway => DRAG_TARGET_MIDWAY_HINT,
        Hint::DragKeysMidway if mcp => MCP_DRAG_KEYS_MIDWAY_HINT,
        Hint::DragKeysMidway => DRAG_KEYS_MIDWAY_HINT,
        Hint::PixelSensitive if mcp => MCP_PIXEL_SENSITIVE_HINT,
        Hint::PixelSensitive => PIXEL_SENSITIVE_HINT,
        Hint::PixelUserActive if mcp => MCP_PIXEL_USER_ACTIVE_HINT,
        Hint::PixelUserActive => PIXEL_USER_ACTIVE_HINT,
        Hint::ResizeNotFound if mcp => MCP_RESIZE_NOT_FOUND_HINT,
        Hint::ResizeNotFound => RESIZE_NOT_FOUND_HINT,
        Hint::ResizeGoneAfterRequest if mcp => MCP_RESIZE_GONE_AFTER_REQUEST_HINT,
        Hint::ResizeGoneAfterRequest => RESIZE_GONE_AFTER_REQUEST_HINT,
        Hint::ResizeDenied => RESIZE_DENIED_HINT,
        Hint::ResizeDisabled if mcp => MCP_RESIZE_DISABLED_HINT,
        Hint::ResizeDisabled => RESIZE_DISABLED_HINT,
        Hint::ResizeUserActive if mcp => MCP_RESIZE_USER_ACTIVE_HINT,
        Hint::ResizeUserActive => RESIZE_USER_ACTIVE_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::ResizeWindowState => RESIZE_WINDOW_STATE_HINT,
        Hint::ResizeTooLarge => RESIZE_TOO_LARGE_HINT,
        Hint::ResizeNotResponding if mcp => MCP_RESIZE_NOT_RESPONDING_HINT,
        Hint::ResizeNotResponding => RESIZE_NOT_RESPONDING_HINT,
        // 道具やサブコマンドの名前を含まない文なので、CLI と MCP で同じ (D-151)
        Hint::OffMonitor => OFF_MONITOR_HINT,
        Hint::CursorClipped => CURSOR_CLIPPED_HINT,
        // 検証は呼ばれ方を知らないので、CLI と MCP で同じ (D-152)
        Hint::TitleNamingDenied => TITLE_NAMING_HINT,
        Hint::ClipboardUserActive if mcp => MCP_CLIPBOARD_USER_ACTIVE_HINT,
        Hint::ClipboardUserActive => CLIPBOARD_USER_ACTIVE_HINT,
        // 道具やサブコマンドの名前を含まない文なので、CLI と MCP で同じ (D-157)
        Hint::ClipboardBusy => CLIPBOARD_BUSY_HINT,
        Hint::ClipboardEmptied => CLIPBOARD_EMPTIED_HINT,
        // 始まりは同じで、長く待つ道の 1 文だけが違う: MCP は guide の節 wait_for (D-190)、CLI は `--retry-for-ms` (D-248)
        Hint::ForegroundWait if mcp => MCP_FOREGROUND_WAIT_HINT,
        Hint::ForegroundWait => FOREGROUND_WAIT_HINT,
        // 道具やサブコマンドの名前の書き方を含まない文なので、CLI と MCP で同じ (D-178)
        Hint::RegionOutsideWindow => REGION_OUTSIDE_WINDOW_HINT,
        Hint::MinimizeNotFound if mcp => MCP_MINIMIZE_NOT_FOUND_HINT,
        Hint::MinimizeNotFound => MINIMIZE_NOT_FOUND_HINT,
        Hint::MinimizeGoneAfterRequest if mcp => MCP_MINIMIZE_GONE_AFTER_REQUEST_HINT,
        Hint::MinimizeGoneAfterRequest => MINIMIZE_GONE_AFTER_REQUEST_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::MinimizeDenied => MINIMIZE_DENIED_HINT,
        Hint::MinimizeDisabled if mcp => MCP_MINIMIZE_DISABLED_HINT,
        Hint::MinimizeDisabled => MINIMIZE_DISABLED_HINT,
        Hint::MinimizeUserActive if mcp => MCP_MINIMIZE_USER_ACTIVE_HINT,
        Hint::MinimizeUserActive => MINIMIZE_USER_ACTIVE_HINT,
        Hint::MinimizeNotResponding if mcp => MCP_MINIMIZE_NOT_RESPONDING_HINT,
        Hint::MinimizeNotResponding => MINIMIZE_NOT_RESPONDING_HINT,
        Hint::RestoreNotFound if mcp => MCP_RESTORE_NOT_FOUND_HINT,
        Hint::RestoreNotFound => RESTORE_NOT_FOUND_HINT,
        Hint::RestoreGoneAfterRequest if mcp => MCP_RESTORE_GONE_AFTER_REQUEST_HINT,
        Hint::RestoreGoneAfterRequest => RESTORE_GONE_AFTER_REQUEST_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::RestoreDenied => RESTORE_DENIED_HINT,
        Hint::RestoreDisabled if mcp => MCP_RESTORE_DISABLED_HINT,
        Hint::RestoreDisabled => RESTORE_DISABLED_HINT,
        Hint::RestoreUserActive if mcp => MCP_RESTORE_USER_ACTIVE_HINT,
        Hint::RestoreUserActive => RESTORE_USER_ACTIVE_HINT,
        Hint::RestoreNotResponding if mcp => MCP_RESTORE_NOT_RESPONDING_HINT,
        Hint::RestoreNotResponding => RESTORE_NOT_RESPONDING_HINT,
        Hint::RestoreFrontElsewhere if mcp => MCP_RESTORE_FRONT_ELSEWHERE_HINT,
        Hint::RestoreFrontElsewhere => RESTORE_FRONT_ELSEWHERE_HINT,
        Hint::WatchNotFound if mcp => MCP_WATCH_NOT_FOUND_HINT,
        Hint::WatchNotFound => WATCH_NOT_FOUND_HINT,
        Hint::WatchDenied => WATCH_DENIED_HINT,
        Hint::EndSessionNotFound if mcp => MCP_END_SESSION_NOT_FOUND_HINT,
        Hint::EndSessionNotFound => END_SESSION_NOT_FOUND_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::EndSessionDenied => END_SESSION_DENIED_HINT,
        Hint::EndSessionUserActive if mcp => MCP_END_SESSION_USER_ACTIVE_HINT,
        Hint::EndSessionUserActive => END_SESSION_USER_ACTIVE_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::ScrollUntil => SCROLL_UNTIL_HINT,
        Hint::BackgroundClickNotFound if mcp => MCP_BACKGROUND_CLICK_NOT_FOUND_HINT,
        Hint::BackgroundClickNotFound => BACKGROUND_CLICK_NOT_FOUND_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::BackgroundClickDenied => BACKGROUND_CLICK_DENIED_HINT,
        Hint::BackgroundClickDisabled if mcp => MCP_BACKGROUND_CLICK_DISABLED_HINT,
        Hint::BackgroundClickDisabled => BACKGROUND_CLICK_DISABLED_HINT,
        Hint::BackgroundClickUserActive if mcp => MCP_BACKGROUND_CLICK_USER_ACTIVE_HINT,
        Hint::BackgroundClickUserActive => BACKGROUND_CLICK_USER_ACTIVE_HINT,
        Hint::BackgroundClickMinimized if mcp => MCP_BACKGROUND_CLICK_MINIMIZED_HINT,
        Hint::BackgroundClickMinimized => BACKGROUND_CLICK_MINIMIZED_HINT,
        Hint::BackgroundClickNotResponding if mcp => MCP_BACKGROUND_CLICK_NOT_RESPONDING_HINT,
        Hint::BackgroundClickNotResponding => BACKGROUND_CLICK_NOT_RESPONDING_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::BackgroundClickOutside => BACKGROUND_CLICK_OUTSIDE_HINT,
        Hint::BackgroundClickUnsupported => BACKGROUND_CLICK_UNSUPPORTED_HINT,
        Hint::BackgroundClickDownOnly => BACKGROUND_CLICK_DOWN_ONLY_HINT,
        Hint::FlashNotFound if mcp => MCP_FLASH_NOT_FOUND_HINT,
        Hint::FlashNotFound => FLASH_NOT_FOUND_HINT,
        // コマンドの書き方を含まない文なので、CLI と MCP で同じ
        Hint::FlashDenied => FLASH_DENIED_HINT,
        Hint::FlashNotResponding if mcp => MCP_FLASH_NOT_RESPONDING_HINT,
        Hint::FlashNotResponding => FLASH_NOT_RESPONDING_HINT,
    }
}

/// 終了コードごとの既定の次の手。CLI は `ErrorKind::hint` のまま
pub fn default_hint(kind: ErrorKind, surface: Surface) -> &'static str {
    if surface == Surface::Cli {
        return kind.hint();
    }
    match kind {
        ErrorKind::Usage => "引数を直す。道具の inputSchema (tools/list) と guide の道具を見る",
        ErrorKind::InvalidScript => {
            "操作列の JSON を直す。書式は run の道具の inputSchema。未知のフィールドは書かない"
        }
        ErrorKind::PolicyDenied => {
            "人間の設定で拒否されている。回避せず、何を許可してほしいかを人間に伝える。error.fix があれば、その文をそのまま人間に伝える (設定は自分で書き換えない。今の許可は config の道具で確かめられる)"
        }
        ErrorKind::ForegroundGuard => {
            "何も送っていない。入力が届く先のウィンドウが許可されていないか、前面にない。windows の道具で対象を確かめ、先に focus の道具で対象を前面にしてから再試行する (run なら先頭に focus)。focus が focus_failed なら、繰り返さず人間に前面に出してもらう"
        }
        ErrorKind::WindowNotFound => {
            "対象のウィンドウが見つからない、最小化されている、または画面の外。撮影も読み取りもしていない (操作の後の shot オブジェクトや run の screenshot か find なら、それより前の操作は済んでいるので、やり直す前に状態を見る)。windows の道具で実行ファイル名と題名を確かめる。起動した直後なら数秒待つ。別の仮想デスクトップにあるなどで画面に出ていない窓 (cloaked) も見つからないので、windows の include_hidden: true の hidden_windows に無いことを見るまで、アプリが落ちたと決めない。最小化なら restore の道具で前面を変えずに戻してからやり直す (foreground_guard の front_elsewhere なら人間に戻してもらう)"
        }
        ErrorKind::ElementNotFound => {
            "何もしていない。その名前と種類で文字列を持つ要素が無い。find の道具で要素の名前と種類を確かめる (name は部分一致 (大文字小文字を無視)、name_exact は完全一致)"
        }
        // 待つ時間を status の道具の retry_after_ms で読む (D-073。CLI には status が無いので CLI の文は変えない)
        ErrorKind::UserActive => MCP_USER_ACTIVE_HINT,
        // 以下はコマンド名を含まない文なので、CLI と同じ文を返す (14 は D-066、15 は D-068、16 は D-113)
        ErrorKind::Internal
        | ErrorKind::Config
        | ErrorKind::Stopped
        | ErrorKind::OsError
        | ErrorKind::ForbiddenDevEnv
        | ErrorKind::FocusFailed
        | ErrorKind::DesktopUnavailable
        | ErrorKind::WaitTimeout
        | ErrorKind::InputBusy => kind.hint(),
    }
}

/// 実行器が操作に入った後の失敗で、hint の頭に足す「実行済み」の一文 (D-065)。`executed` (k) は完了した操作の数、
/// `partial` は失敗した操作の副作用を一部でも起こしたか、`failed_index` (i) は失敗した操作の添字。
/// 足すかどうかの判定はここだけに置く: k == 0 で partial でなければ空文字 (hint は元のまま)。
/// partial のときの結びは「止まった所から先について」で、続く個々の hint の「何も送っていない」は、
/// 止まった束から先の話として読む (type の途中で断ったときに前半と食い違わないように)。
/// 断った (4、7) 場合だけでなく、停止 (6)、OS の失敗 (8)、focus と close の途中にも付くので、中立の語にする。
/// `keys_sent` は失敗した操作が repeat 2 以上の key か key_repeat のときだけ Some (操作の名前と、その操作で送り終えた
/// 回数。D-168、D-256)。
/// 頭の一文を付けるときだけ、partial の文の後に回数の一文を入れる (k == 0 で partial でなければ付けない。
/// そのとき回数は 0 で、進み具合の `keys_sent` で分かる)
pub fn done_prefix(
    executed: usize,
    partial: bool,
    failed_index: usize,
    surface: Surface,
    keys_sent: Option<(&str, usize)>,
) -> String {
    if executed == 0 && !partial {
        return String::new();
    }
    let mut s = String::new();
    match executed {
        0 => {}
        1 => s.push_str("actions[0] は実行済み (executed=1)。"),
        k => s.push_str(&format!(
            "actions[0]〜actions[{}] は実行済み (executed={k})。",
            k - 1
        )),
    }
    if partial {
        s.push_str(&format!(
            "actions[{failed_index}] も途中まで行った (partial=true)。"
        ));
    }
    if let Some((name, n)) = keys_sent {
        s.push_str(&format!(
            "actions[{failed_index}] の {name} は keys_sent={n} 回送った (打ち直すなら残りの回数だけ)。"
        ));
    }
    s.push_str(match surface {
        Surface::Cli => {
            "操作ごと打ち直さない。残りは、以下の hint に従い、ai-cu windows や ai-cu shot で状態を見直してから送る。"
        }
        Surface::Mcp => {
            "操作ごと打ち直さない。残りは、以下の hint に従い、windows や shot の道具で状態を見直してから送る。"
        }
    });
    if partial {
        s.push_str(&format!(
            "以下は actions[{failed_index}] の止まった所から先について (それより前に起こしたことはそのまま): "
        ));
    } else {
        s.push_str(&format!(
            "以下は失敗した actions[{failed_index}] について: "
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 実行済みの一文 (D-065): 範囲の書き方は k で変わり、何も済んでいなければ空。MCP の文に CLI の書き方を出さない
    #[test]
    fn done_prefix_ranges_surfaces_and_empty() {
        assert_eq!(done_prefix(0, false, 0, Surface::Cli, None), "");
        assert_eq!(done_prefix(0, false, 0, Surface::Mcp, None), "");
        assert_eq!(
            done_prefix(1, false, 1, Surface::Cli, None),
            "actions[0] は実行済み (executed=1)。操作ごと打ち直さない。残りは、以下の hint に従い、ai-cu windows や ai-cu shot で状態を見直してから送る。以下は失敗した actions[1] について: "
        );
        assert_eq!(
            done_prefix(3, false, 3, Surface::Mcp, None),
            "actions[0]〜actions[2] は実行済み (executed=3)。操作ごと打ち直さない。残りは、以下の hint に従い、windows や shot の道具で状態を見直してから送る。以下は失敗した actions[3] について: "
        );
        assert_eq!(
            done_prefix(0, true, 0, Surface::Cli, None),
            "actions[0] も途中まで行った (partial=true)。操作ごと打ち直さない。残りは、以下の hint に従い、ai-cu windows や ai-cu shot で状態を見直してから送る。以下は actions[0] の止まった所から先について (それより前に起こしたことはそのまま): "
        );
        assert_eq!(
            done_prefix(2, true, 2, Surface::Mcp, None),
            "actions[0]〜actions[1] は実行済み (executed=2)。actions[2] も途中まで行った (partial=true)。操作ごと打ち直さない。残りは、以下の hint に従い、windows や shot の道具で状態を見直してから送る。以下は actions[2] の止まった所から先について (それより前に起こしたことはそのまま): "
        );
        assert!(
            done_prefix(2, true, 2, Surface::Cli, None)
                .starts_with("actions[0]〜actions[1] は実行済み (executed=2)。actions[2] も途中まで行った (partial=true)。")
        );
        // partial のときは「失敗した…について」を言わない (続く「何も送っていない」と食い違うため)
        assert!(!done_prefix(0, true, 0, Surface::Cli, None).contains("以下は失敗した"));
        assert!(!done_prefix(2, true, 2, Surface::Mcp, None).contains("以下は失敗した"));
        for (k, p) in [(1, false), (3, false), (0, true), (2, true)] {
            let s = done_prefix(k, p, k, Surface::Mcp, None);
            assert!(!s.contains("ai-cu"), "{s}");
            assert!(!s.contains("--"), "{s}");
        }
    }

    /// key の回数の一文 (D-168): partial の文の後、「操作ごと打ち直さない」の前、「以下は」より前に入る。
    /// executed 0 で partial でなければ頭の一文ごと付けない。両方の呼ばれ方で同じ文
    #[test]
    fn done_prefix_names_keys_sent() {
        let sent = "actions[0] の key は keys_sent=2 回送った (打ち直すなら残りの回数だけ)。";
        for s in SURFACES {
            let p = done_prefix(0, true, 0, s, Some(("key", 2)));
            let order = [
                "actions[0] も途中まで行った (partial=true)。",
                sent,
                "操作ごと打ち直さない",
                "以下は",
            ];
            let at: Vec<usize> = order
                .iter()
                .map(|w| p.find(w).unwrap_or_else(|| panic!("{w}: {p}")))
                .collect();
            assert!(at.windows(2).all(|w| w[0] < w[1]), "{p}");
            assert!(
                p.starts_with(&format!(
                    "actions[0] も途中まで行った (partial=true)。{sent}"
                )),
                "{p}"
            );
        }
        assert_eq!(done_prefix(0, false, 0, Surface::Mcp, Some(("key", 0))), "");
        let p = done_prefix(2, false, 2, Surface::Mcp, Some(("key", 0)));
        assert!(
            p.starts_with(
                "actions[0]〜actions[1] は実行済み (executed=2)。actions[2] の key は keys_sent=0 回送った (打ち直すなら残りの回数だけ)。操作ごと打ち直さない"
            ),
            "{p}"
        );
        assert!(!done_prefix(2, false, 2, Surface::Mcp, None).contains("keys_sent"));
        // key_repeat (D-256) は操作の名前だけが替わる
        assert_eq!(
            done_prefix(0, true, 0, Surface::Cli, Some(("key_repeat", 2))),
            done_prefix(0, true, 0, Surface::Cli, Some(("key", 2)))
                .replace(" の key は ", " の key_repeat は ")
        );
    }

    const SURFACES: [Surface; 2] = [Surface::Cli, Surface::Mcp];

    /// MCP の文は道具の名前で書く (CLI の書き方を出さない)。既定の文も含めて総当たりで見る
    #[test]
    fn mcp_hints_never_mention_cli_syntax() {
        let all: Vec<&str> = Hint::ALL
            .iter()
            .map(|h| hint(*h, Surface::Mcp))
            .chain(
                ErrorKind::ALL
                    .iter()
                    .map(|k| default_hint(*k, Surface::Mcp)),
            )
            .collect();
        for h in all {
            // `ai-cu windows` のようなサブコマンドの書き方 (「ai-cu を起動した側」のような地の文はよい)
            let subcommand = h
                .match_indices("ai-cu ")
                .any(|(i, m)| h[i + m.len()..].starts_with(|c: char| c.is_ascii_alphabetic()));
            assert!(!subcommand, "{h}");
            assert!(!h.contains("`ai-cu"), "{h}");
            assert!(!h.contains("--"), "{h}");
        }
    }

    /// hidden_allowed の hint は、隠れた窓そのものを読む旗を呼ばれ方の書き方で伝え、
    /// 見えているが題名の無い窓やツールウィンドウは hidden_windows に出ないことを言う (D-099)
    #[test]
    fn windows_hidden_allowed_hint_mentions_include_hidden() {
        let cli = hint(Hint::WindowsHiddenAllowed, Surface::Cli);
        assert!(cli.contains("--include-hidden"), "{cli}");
        let mcp = hint(Hint::WindowsHiddenAllowed, Surface::Mcp);
        assert!(mcp.contains("include_hidden"), "{mcp}");
        assert!(!mcp.contains("--include-hidden"), "{mcp}");
        for h in [cli, mcp] {
            assert!(h.contains("ツールウィンドウ"), "{h}");
        }
    }

    /// cloaked の hint は、落ちたと決めないこと、どの窓かの読み方、人間に頼むことを、呼ばれ方の書き方で言う (D-257)
    #[test]
    fn windows_cloaked_hint_says_not_crashed_and_how_to_read() {
        let cli = hint(Hint::WindowsCloaked, Surface::Cli);
        assert!(
            cli.contains("ai-cu windows --include-hidden で読める ("),
            "{cli}"
        );
        let mcp = hint(Hint::WindowsCloaked, Surface::Mcp);
        assert!(
            mcp.contains("windows の include_hidden: true で読める ("),
            "{mcp}"
        );
        assert!(!mcp.contains("--"), "{mcp}");
        assert!(!mcp.contains("ai-cu "), "{mcp}");
        for h in [cli, mcp] {
            for s in ["落ちた", "決めない", "人間に"] {
                assert!(h.contains(s), "{s}: {h}");
            }
        }
    }

    /// 一覧が空のときの 2 つの hint は、CLI と MCP のどちらでも、持ち主の実行ファイル名が許可の名前と違う窓
    /// (exe を写して名前を変えた、など) は一覧に出ず other_windows に数えられることを独立した 1 文で言う (D-179)
    #[test]
    fn windows_empty_hints_mention_renamed_exe() {
        for kind in [Hint::WindowsHiddenAllowed, Hint::WindowsEmpty] {
            for surface in [Surface::Cli, Surface::Mcp] {
                let h = hint(kind, surface);
                assert!(h.contains("other_windows に数えられる。"), "{h}");
                assert!(h.contains("名前を変えた"), "{h}");
                assert!(h.contains("allow.processes の名前と違う"), "{h}");
            }
        }
    }

    /// CLI の文は D-056 の前と一字一句同じ (定数と `ErrorKind::hint` をそのまま返す)
    #[test]
    fn cli_hints_unchanged() {
        let expected = [
            (Hint::MouseGuard, MOUSE_GUARD_HINT),
            (Hint::KeyboardGuard, KEYBOARD_GUARD_HINT),
            (Hint::Elevated, ELEVATED_HINT),
            (Hint::SelfWindow, SELF_WINDOW_HINT),
            (Hint::HostWindow, HOST_WINDOW_HINT),
            (Hint::HostCapture, HOST_CAPTURE_HINT),
            (Hint::CaptureOccluded, CAPTURE_OCCLUDED_HINT),
            (Hint::CaptureOccludedIme, CAPTURE_OCCLUDED_HINT),
            (Hint::FocusNotFound, FOCUS_NOT_FOUND_HINT),
            (Hint::FocusMinimized, FOCUS_MINIMIZED_HINT),
            (Hint::FocusRefused, FOCUS_REFUSED_HINT),
            (Hint::FocusRefusedConsole, FOCUS_REFUSED_HINT),
            (Hint::FocusRefusedSameApp, FOCUS_REFUSED_HINT),
            (Hint::FocusDenied, FOCUS_DENIED_HINT),
            (Hint::FocusUserActive, FOCUS_USER_ACTIVE_HINT),
            (Hint::ScreenWait, SCREEN_WAIT_HINT),
        ];
        for (h, s) in expected {
            assert_eq!(hint(h, Surface::Cli), s, "{h:?}");
        }
        // 文の中身も固定する。D-056 の直前 (0460a92) の src/run.rs から一字一句写した値と比べる
        // (上の比較は hint() が定数を返すことしか見ないので、定数そのものの書き換えはここで捕まえる)。
        // FOCUS_MINIMIZED_HINT だけは、最小化の次の手を「restore してから focus」に書き換えた D-182 の文を写す
        let snapshot: [(&str, &str); 12] = [
            (
                MOUSE_GUARD_HINT,
                "何も送っていない。クリックする点の下に、許可されていないウィンドウ (タスクバーや別のアプリ) がある。先に focus で対象を前面にし (一手ずつなら `ai-cu focus`、操作列なら先頭に focus)、`ai-cu windows` の rect の中の点を使う。focus が 11 なら、人間に前面に出してもらう",
            ),
            (
                KEYBOARD_GUARD_HINT,
                "何も送っていない。キーと文字は前面のウィンドウに届くが、前面が許可されたウィンドウではない。先に focus で対象を前面にしてから送る (一手ずつなら `ai-cu focus`、操作列なら先頭に focus)。focus が 11 なら、人間に前面に出してもらう",
            ),
            (
                ELEVATED_HINT,
                "何も送っていない。管理者権限のウィンドウ (またはそう判定できないウィンドウ) には送れない。人間に操作してもらう",
            ),
            (
                SELF_WINDOW_HINT,
                "何も送っていない。届く先が ai-cu を動かしている端末のウィンドウなので送らない。カウントダウンの間に対象のウィンドウを前面にするか、操作列の先頭に対象への focus を入れる",
            ),
            (
                FOCUS_NOT_FOUND_HINT,
                "何も送っていない。その実行ファイル名 (と題名) の見えているウィンドウが無い。`ai-cu windows` で名前と題名を確かめる。起動した直後なら数秒待って `windows` を見直す",
            ),
            (
                FOCUS_MINIMIZED_HINT,
                "何も送っていない。対象は最小化されている。focus は復元しない (人が別のアプリを使っていても前面を奪えてしまうため)。restore で前面を変えずに戻してから focus し直す。restore が front_elsewhere で断られたら、人間に戻してもらい、windows で確かめてから focus し直す",
            ),
            (
                FOCUS_REFUSED_HINT,
                "何も送っていない。Windows が前面の切り替えを断った (人が別のアプリを使っている)。繰り返さず、人間に対象を前面に出してもらう。タスクバーや Alt+Tab、他のツールで前面にしようとしない",
            ),
            (
                FOCUS_DENIED_HINT,
                "何も送っていない。前面にしようとしたウィンドウが許可されていない。何を許可してほしいかを人間に伝える",
            ),
            (
                FOCUS_USER_ACTIVE_HINT,
                "何も送っていない。人がマウスやキーボードを使っている最中なので、対象を前面にしなかった (ai-cu 自身の run の直後も含む)。数秒待って 1 回だけ再試行し、だめなら人間に確かめる",
            ),
            (
                HOST_WINDOW_HINT,
                "何も送っていない。届く先が ai-cu を起動した側 (エージェント、シェル、端末) のウィンドウなので、設定にかかわらず送らない。先に focus で対象のアプリを前面にしてから送る",
            ),
            (
                HOST_CAPTURE_HINT,
                "何もしていない。対象が ai-cu を起動した側 (エージェント、シェル、端末) のウィンドウなので、設定にかかわらず撮らず、読まない。別のアプリを対象にする",
            ),
            (
                CAPTURE_OCCLUDED_HINT,
                "何も撮っていない。対象のウィンドウの一部が別のウィンドウに隠れていて、矩形で撮るとそのウィンドウの中身が写り込む。先に focus で対象を前面にしてから撮る (一手ずつなら `ai-cu focus PROCESS --shot PATH --window PROCESS`)",
            ),
        ];
        for (now, before) in snapshot {
            assert_eq!(now, before);
        }
        for k in ErrorKind::ALL {
            assert_eq!(default_hint(k, Surface::Cli), k.hint(), "{k:?}");
        }
        // 断られた理由が人と断定できないときの CLI の文は、人が別のアプリを使っているとは言わない
        for h in [Hint::FocusHostFront, Hint::FocusRefusedUnknown] {
            assert!(!hint(h, Surface::Cli).contains("人が別のアプリ"), "{h:?}");
        }
    }

    /// 撮影の隠れの MCP の文は、覆う窓を error.detail で読めることと、focus が通っても foreground_guard が続くときの次の手を書く。
    /// 他の MCP の文と同じく失敗は code の名前で書く (終了コードの数は CLI の書き方)。
    /// 写り込みの守りの迂回になる region は勧めず、普通の隠れの文なので IME の名は書かない (IME の回は
    /// `CaptureOccludedIme`。D-250)。CLI の文は D-056 の固定のまま (D-135)
    #[test]
    fn mcp_occluded_hint_says_what_to_do_when_focus_does_not_help() {
        let mcp = hint(Hint::CaptureOccluded, Surface::Mcp);
        for s in ["error.detail", "find", "人間"] {
            assert!(mcp.contains(s), "{s}: {mcp}");
        }
        // 次の手は「focus が通っても」の後ろに、繰り返さないことと、窓を片付けてもらうことを書く
        let (_, after) = mcp
            .split_once("focus が通っても同じ foreground_guard が続くなら")
            .unwrap_or_else(|| panic!("focus が通っても: {mcp}"));
        for s in ["繰り返さず", "find", "片付け", "人間"] {
            assert!(after.contains(s), "{s}: {after}");
        }
        for s in ["region", "IME"] {
            assert!(!mcp.contains(s), "{s}: {mcp}");
        }
        let cli = hint(Hint::CaptureOccluded, Surface::Cli);
        assert!(!cli.contains("focus が通っても"), "{cli}");
    }

    /// 覆う窓が IME の候補の窓とみられるときの MCP の文は、変換を続けたまま撮る手 (同じ window に region を足す) を書く。
    /// enter と esc は、自分が対象に打った変換のときだけ勧め、それ以外は送らないと書いて focus と人間に頼む手を残す
    /// (キーは前面の窓に届くので、人の打ちかけの文字を確定するか消しうる)。CLI の文は普通の隠れと同じ (D-135、D-250)
    #[test]
    fn mcp_occluded_ime_hint_says_how_to_shoot_while_composing() {
        let mcp = hint(Hint::CaptureOccludedIme, Surface::Mcp);
        for s in [
            "error.detail",
            "visible",
            "同じ window の指定に",
            "region",
            "find",
            "人間",
        ] {
            assert!(mcp.contains(s), "{s}: {mcp}");
        }
        // enter と esc の名は「自分が対象に打った変換なら」より前に出ない
        let (before, after) = mcp
            .split_once("自分が対象に打った変換なら")
            .unwrap_or_else(|| panic!("自分が対象に打った変換なら: {mcp}"));
        for s in ["enter", "esc"] {
            assert!(!before.contains(s), "{s}: {before}");
        }
        // 自分の変換の手 (確定か取り消し) の後ろに、そうでないときの手が続く
        let (own, others) = after
            .split_once("自分が打った変換でなければ、enter も esc も送らない")
            .unwrap_or_else(|| panic!("自分が打った変換でなければ: {after}"));
        for s in ["enter で確定", "esc で取り消し"] {
            assert!(own.contains(s), "{s}: {own}");
            assert!(!others.contains(s), "{s}: {others}");
        }
        for s in ["focus の道具を 1 回試し", "繰り返さず", "人間"] {
            assert!(others.contains(s), "{s}: {others}");
        }
        assert_eq!(
            hint(Hint::CaptureOccludedIme, Surface::Cli),
            CAPTURE_OCCLUDED_HINT
        );
    }

    /// `Hint::ALL` が全ての種類を 1 回ずつ並べている (総当たりの検査はこの一覧を回るので、足し忘れを捕まえる)。
    /// 種類を足すと、下の match に腕が要り (網羅の検査)、番号が ALL の長さを超えるので失敗する
    #[test]
    fn hint_all_lists_every_variant_once() {
        fn index(h: Hint) -> usize {
            match h {
                Hint::MouseGuard => 0,
                Hint::KeyboardGuard => 1,
                Hint::Elevated => 2,
                Hint::SelfWindow => 3,
                Hint::HostWindow => 4,
                Hint::HostCapture => 5,
                Hint::CaptureOccluded => 6,
                Hint::HostUnknown => 7,
                Hint::FocusNotFound => 8,
                Hint::FocusMinimized => 9,
                Hint::FocusRefused => 10,
                Hint::FocusHostFront => 11,
                Hint::FocusRefusedUnknown => 12,
                Hint::FocusDenied => 13,
                Hint::FocusUserActive => 14,
                Hint::CloseNotFound => 15,
                Hint::CloseDenied => 16,
                Hint::CloseUserActive => 17,
                Hint::CloseDisabled => 18,
                Hint::KeysHeld => 19,
                Hint::WindowsHiddenAllowed => 20,
                Hint::WindowsEmpty => 21,
                Hint::CaptureSensitive => 22,
                Hint::ScreenWait => 23,
                Hint::PasswordField => 24,
                Hint::ForegroundChanged => 25,
                Hint::LeadUserActive => 26,
                Hint::TargetChanged => 27,
                Hint::DragGuardMidway => 28,
                Hint::PixelSensitive => 29,
                Hint::PixelUserActive => 30,
                Hint::PasswordFieldMouse => 31,
                Hint::ResizeNotFound => 32,
                Hint::ResizeDenied => 33,
                Hint::ResizeDisabled => 34,
                Hint::ResizeUserActive => 35,
                Hint::ResizeWindowState => 36,
                Hint::ResizeTooLarge => 37,
                Hint::ResizeGoneAfterRequest => 38,
                Hint::ResizeNotResponding => 39,
                Hint::OffMonitor => 40,
                Hint::CursorClipped => 41,
                Hint::TitleNamingDenied => 42,
                Hint::ClipboardUserActive => 43,
                Hint::ClipboardBusy => 44,
                Hint::ClipboardEmptied => 45,
                Hint::FocusRefusedConsole => 46,
                Hint::ForegroundWait => 47,
                Hint::RegionOutsideWindow => 48,
                Hint::MinimizeNotFound => 49,
                Hint::MinimizeGoneAfterRequest => 50,
                Hint::MinimizeDenied => 51,
                Hint::MinimizeDisabled => 52,
                Hint::MinimizeUserActive => 53,
                Hint::MinimizeNotResponding => 54,
                Hint::RestoreNotFound => 55,
                Hint::RestoreGoneAfterRequest => 56,
                Hint::RestoreDenied => 57,
                Hint::RestoreDisabled => 58,
                Hint::RestoreUserActive => 59,
                Hint::RestoreNotResponding => 60,
                Hint::RestoreFrontElsewhere => 61,
                Hint::TargetChangedHeld => 62,
                Hint::TargetMismatch => 63,
                Hint::DragTargetMidway => 64,
                Hint::DragKeysMidway => 65,
                Hint::WatchNotFound => 66,
                Hint::WatchDenied => 67,
                Hint::CaptureOccludedIme => 68,
                Hint::EndSessionNotFound => 69,
                Hint::EndSessionDenied => 70,
                Hint::EndSessionUserActive => 71,
                Hint::ScrollUntil => 72,
                Hint::WindowsCloaked => 73,
                Hint::FocusRefusedSameApp => 74,
                Hint::BackgroundClickNotFound => 75,
                Hint::BackgroundClickDenied => 76,
                Hint::BackgroundClickDisabled => 77,
                Hint::BackgroundClickUserActive => 78,
                Hint::BackgroundClickMinimized => 79,
                Hint::BackgroundClickNotResponding => 80,
                Hint::BackgroundClickOutside => 81,
                Hint::BackgroundClickUnsupported => 82,
                Hint::BackgroundClickDownOnly => 83,
                Hint::FlashNotFound => 84,
                Hint::FlashDenied => 85,
                Hint::FlashNotResponding => 86,
                Hint::ElevatedFront => 87,
                Hint::ElevatedFrontMidway => 88,
            }
        }
        let mut seen: Vec<usize> = Hint::ALL.iter().map(|h| index(*h)).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..Hint::ALL.len()).collect::<Vec<_>>());
    }

    #[test]
    fn every_kind_reason_surface_has_hint() {
        for s in SURFACES {
            for h in Hint::ALL {
                assert!(!hint(h, s).is_empty(), "{h:?} {s:?}");
            }
            for k in ErrorKind::ALL {
                assert!(!default_hint(k, s).is_empty(), "{k:?} {s:?}");
            }
        }
        // MCP で文を分けた種類は、CLI と違う文になっている
        for h in [
            Hint::MouseGuard,
            Hint::KeyboardGuard,
            Hint::HostWindow,
            Hint::CaptureOccluded,
            Hint::CaptureOccludedIme,
            Hint::CaptureSensitive,
            Hint::HostUnknown,
            Hint::FocusNotFound,
            Hint::FocusRefused,
            Hint::FocusRefusedConsole,
            Hint::FocusRefusedSameApp,
            Hint::FocusHostFront,
            Hint::FocusRefusedUnknown,
            Hint::CloseNotFound,
            Hint::CloseDisabled,
            Hint::FocusUserActive,
            Hint::CloseUserActive,
            Hint::KeysHeld,
            Hint::WindowsHiddenAllowed,
            Hint::WindowsEmpty,
            Hint::WindowsCloaked,
            Hint::PasswordField,
            Hint::ForegroundChanged,
            Hint::PasswordFieldMouse,
            Hint::LeadUserActive,
            Hint::TargetChanged,
            Hint::TargetChangedHeld,
            Hint::TargetMismatch,
            Hint::DragGuardMidway,
            Hint::DragTargetMidway,
            Hint::DragKeysMidway,
            Hint::PixelUserActive,
            Hint::ResizeNotFound,
            Hint::ResizeGoneAfterRequest,
            Hint::ResizeDisabled,
            Hint::ResizeUserActive,
            Hint::ResizeNotResponding,
            Hint::ClipboardUserActive,
            Hint::ForegroundWait,
            Hint::MinimizeNotFound,
            Hint::MinimizeGoneAfterRequest,
            Hint::MinimizeDisabled,
            Hint::MinimizeUserActive,
            Hint::MinimizeNotResponding,
            Hint::RestoreNotFound,
            Hint::RestoreGoneAfterRequest,
            Hint::RestoreDisabled,
            Hint::RestoreUserActive,
            Hint::RestoreNotResponding,
            Hint::RestoreFrontElsewhere,
            Hint::WatchNotFound,
            Hint::EndSessionNotFound,
            Hint::EndSessionUserActive,
            Hint::BackgroundClickNotFound,
            Hint::BackgroundClickDisabled,
            Hint::BackgroundClickUserActive,
            Hint::BackgroundClickMinimized,
            Hint::BackgroundClickNotResponding,
            Hint::FlashNotFound,
            Hint::FlashNotResponding,
        ] {
            assert_ne!(hint(h, Surface::Cli), hint(h, Surface::Mcp), "{h:?}");
        }
        // 起動した側を特定できないときは、focus を次の手として勧めない
        for s in SURFACES {
            let h = hint(Hint::HostUnknown, s);
            assert!(h.contains("focus や再試行では変わらない"), "{h}");
            // 読み取りの tree はホスト不明でも通るので、使えるものの列挙に入れる (D-084)
            assert!(h.contains("find、tree、text"), "{h}");
        }
        // 前面がホストで断られたときは、人間に頼み、wait_for の foreground: true で待つと書く (D-167)
        let h = hint(Hint::FocusHostFront, Surface::Mcp);
        assert!(h.contains("人間") && h.contains("foreground"), "{h}");
        assert!(!h.contains("人が別のアプリ"), "{h}");
        // 補助プロセスでも断られた後の文 (D-057)。補助を試したことを書く
        assert!(h.contains("補助プロセス"), "{h}");
    }

    /// MCP の focus の断りの 5 つの文は、次の手として wait_for の foreground: true で待つことを指し、
    /// windows で確かめる旧い句を含まない。CLI の文は D-056 の固定のまま (D-167)
    #[test]
    fn mcp_focus_refusal_hints_point_to_wait_for_foreground() {
        for h in [
            Hint::FocusRefused,
            Hint::FocusRefusedConsole,
            Hint::FocusRefusedSameApp,
            Hint::FocusHostFront,
            Hint::FocusRefusedUnknown,
        ] {
            let m = hint(h, Surface::Mcp);
            assert!(m.contains("wait_for"), "{h:?}: {m}");
            assert!(m.contains("foreground: true"), "{h:?}: {m}");
            assert!(m.contains("待ち直してよい"), "{h:?}: {m}");
            assert!(
                !m.contains("windows で対象の foreground が true"),
                "{h:?}: {m}"
            );
            let c = hint(h, Surface::Cli);
            assert!(!c.contains("wait_for"), "{h:?}: {c}");
        }
    }

    /// 前面が対象と同じアプリの別の窓で断られた MCP の文は、どの窓かの見分け方と、`hwnd` で対象を名指して待つ
    /// ことを言い、AI 自身には前面を取らせない (D-259)
    #[test]
    fn mcp_focus_refused_same_app_hint_names_window_and_waits_by_hwnd() {
        let m = hint(Hint::FocusRefusedSameApp, Surface::Mcp);
        assert_eq!(m, MCP_FOCUS_REFUSED_SAME_APP_HINT);
        for s in [
            "foreground_hwnd",
            "対象の hwnd",
            "1 回クリック",
            "人が使っているとは限らない",
            "or_host: true",
            "click、他のツールで前面にしようとしない",
        ] {
            assert!(m.contains(s), "{s}: {m}");
        }
    }

    /// 前面が別のアプリで断られた MCP の文 (`MCP_FOCUS_REFUSED_HINT`) と、対象と同じアプリの別の窓で断られた文
    /// (`MCP_FOCUS_REFUSED_SAME_APP_HINT`。端末のアプリどうしも含む。D-259) だけが、人が端末に戻るのを待つ
    /// `or_host: true` を勧める。端末が前面で断られた文 (勧めるとすぐ満たされて同じ断りを繰り返す)、
    /// コンソールのアプリ・理由が分からない MCP の文と、CLI の文は含まない (D-199)
    #[test]
    fn mcp_focus_refused_other_and_same_app_hints_alone_mention_or_host() {
        for (h, text) in [
            (Hint::FocusRefused, MCP_FOCUS_REFUSED_HINT),
            (Hint::FocusRefusedSameApp, MCP_FOCUS_REFUSED_SAME_APP_HINT),
        ] {
            let m = hint(h, Surface::Mcp);
            assert_eq!(m, text, "{h:?}");
            for s in [
                "or_host: true",
                "waited[].front",
                "host",
                "数秒空けて focus",
            ] {
                assert!(m.contains(s), "{h:?} {s}: {m}");
            }
        }
        for h in [
            Hint::FocusHostFront,
            Hint::FocusRefusedConsole,
            Hint::FocusRefusedUnknown,
        ] {
            let m = hint(h, Surface::Mcp);
            assert!(!m.contains("or_host"), "{h:?}: {m}");
        }
        for h in Hint::ALL {
            let c = hint(h, Surface::Cli);
            assert!(!c.contains("or_host"), "{h:?}: {c}");
        }
    }

    /// 人が離れれば解ける 10 の MCP の文は status の道具に向け、CLI の文は status を含まない (D-073)。
    /// keys_held の MCP の文は status の note と同じ再試行の手順 (`MCP_KEYS_HELD_RETRY`) を含む
    #[test]
    fn mcp_user_active_hints_point_to_status_and_cli_hints_do_not() {
        let pairs = [
            (
                default_hint(ErrorKind::UserActive, Surface::Mcp),
                default_hint(ErrorKind::UserActive, Surface::Cli),
            ),
            (
                hint(Hint::FocusUserActive, Surface::Mcp),
                hint(Hint::FocusUserActive, Surface::Cli),
            ),
            (
                hint(Hint::CloseUserActive, Surface::Mcp),
                hint(Hint::CloseUserActive, Surface::Cli),
            ),
            (
                hint(Hint::KeysHeld, Surface::Mcp),
                hint(Hint::KeysHeld, Surface::Cli),
            ),
            (
                hint(Hint::LeadUserActive, Surface::Mcp),
                hint(Hint::LeadUserActive, Surface::Cli),
            ),
            (
                hint(Hint::PixelUserActive, Surface::Mcp),
                hint(Hint::PixelUserActive, Surface::Cli),
            ),
            (
                hint(Hint::ResizeUserActive, Surface::Mcp),
                hint(Hint::ResizeUserActive, Surface::Cli),
            ),
            (
                hint(Hint::ClipboardUserActive, Surface::Mcp),
                hint(Hint::ClipboardUserActive, Surface::Cli),
            ),
            (
                hint(Hint::MinimizeUserActive, Surface::Mcp),
                hint(Hint::MinimizeUserActive, Surface::Cli),
            ),
            (
                hint(Hint::RestoreUserActive, Surface::Mcp),
                hint(Hint::RestoreUserActive, Surface::Cli),
            ),
            (
                hint(Hint::EndSessionUserActive, Surface::Mcp),
                hint(Hint::EndSessionUserActive, Surface::Cli),
            ),
            (
                hint(Hint::BackgroundClickUserActive, Surface::Mcp),
                hint(Hint::BackgroundClickUserActive, Surface::Cli),
            ),
        ];
        for (mcp, cli) in pairs {
            assert!(mcp.contains("status"), "{mcp}");
            assert!(!cli.contains("status"), "{cli}");
            assert!(!mcp.contains("数秒待って"), "{mcp}");
        }
        for h in [
            Hint::FocusUserActive,
            Hint::CloseUserActive,
            Hint::LeadUserActive,
            Hint::PixelUserActive,
            Hint::ResizeUserActive,
            Hint::ClipboardUserActive,
            Hint::MinimizeUserActive,
            Hint::RestoreUserActive,
            Hint::EndSessionUserActive,
            Hint::BackgroundClickUserActive,
        ] {
            assert!(hint(h, Surface::Mcp).contains("retry_after_ms"), "{h:?}");
        }
        assert!(default_hint(ErrorKind::UserActive, Surface::Mcp).contains("retry_after_ms"));
        let keys = hint(Hint::KeysHeld, Surface::Mcp);
        assert!(keys.contains(MCP_KEYS_HELD_RETRY), "{keys}");
        assert!(keys.contains("代わりに離す操作を送らない"), "{keys}");
        assert_eq!(hint(Hint::KeysHeld, Surface::Cli), KEYS_HELD_HINT);
    }

    /// 撮る矩形に deny のウィンドウが見えている 7 (D-077): CLI は定数のまま、MCP は道具の名前で書く。
    /// どちらも機密を見せる向きに人を誘わず (設定を緩めるよう頼まない)、region を狭める手と focus の手の両方を書く
    #[test]
    fn capture_sensitive_hint_offers_region_and_focus_and_never_asks_to_loosen() {
        assert_eq!(
            hint(Hint::CaptureSensitive, Surface::Cli),
            CAPTURE_SENSITIVE_HINT
        );
        for s in SURFACES {
            let h = hint(Hint::CaptureSensitive, s);
            assert!(h.starts_with("何も撮っていない。"), "{h}");
            assert!(h.contains("設定を緩めるよう頼まない"), "{h}");
            assert!(h.contains("狭める") && h.contains("focus"), "{h}");
            assert!(h.contains("visible"), "{h}");
        }
        assert!(CAPTURE_SENSITIVE_HINT.contains("`--region`"));
        assert!(!hint(Hint::CaptureSensitive, Surface::Mcp).contains("--"));
    }

    /// パスワード欄の 4 と、読む間に前面が変わった 7 の文 (D-090): 何も送っていないこと、パスワードは人間に打って
    /// もらうこと、Enter や Tab も断ること、許す設定の名前を書く。前面が変わった文は「許可されていない」と言わない
    #[test]
    fn password_field_and_foreground_changed_hints() {
        for s in SURFACES {
            let h = hint(Hint::PasswordField, s);
            for word in [
                "何も送っていない",
                "人間に打ってもらう",
                "Enter や Tab",
                "general.password_input",
                "自分で書き換えない",
            ] {
                assert!(h.contains(word), "{word}: {h}");
            }
            let h = hint(Hint::ForegroundChanged, s);
            assert!(h.starts_with("何も送っていない。"), "{h}");
            assert!(h.contains("前面のウィンドウが変わった"), "{h}");
            assert!(!h.contains("許可されていない"), "{h}");
        }
    }

    /// 右クリックとドロップの点のパスワード欄の 4 の文 (D-149): 何も押していないこと、左クリックは断らないこと、
    /// 許す設定の名前、設定を自分で書き換えないことを書く
    #[test]
    fn password_field_mouse_hint() {
        for s in SURFACES {
            let h = hint(Hint::PasswordFieldMouse, s);
            for word in [
                "何も押していない",
                "何も送っていない",
                "左クリック",
                "general.password_input",
                "自分で書き換えない",
                "error.fix",
            ] {
                assert!(h.contains(word), "{word}: {h}");
            }
        }
    }

    /// resize の文 (D-150): どれも大きさを変えていないと言う。最小化・最大化は resize が元に戻さないことと、
    /// 次の手を reason で書き分けること (最小化は restore、最大化は人に頼む。D-182)、
    /// 換算後の上限超えは validate と dry_run で見えないことを書く。この 2 つは CLI と MCP で同じ文
    #[test]
    fn resize_hints_say_nothing_changed_and_next_steps() {
        for s in SURFACES {
            for h in [
                Hint::ResizeNotFound,
                Hint::ResizeDenied,
                Hint::ResizeDisabled,
                Hint::ResizeUserActive,
                Hint::ResizeWindowState,
                Hint::ResizeTooLarge,
                Hint::ResizeNotResponding,
            ] {
                assert!(
                    hint(h, s).starts_with("窓の大きさは変えていない。"),
                    "{h:?}"
                );
            }
            // 応答しない窓: 送らなかった理由 (後から効いて重なる) と、待って確かめてから 1 回だけ再試行することを書く
            let hung = hint(Hint::ResizeNotResponding, s);
            for word in ["応答していない", "重なり", "windows", "1 回だけ", "人間"] {
                assert!(hung.contains(word), "{word}: {hung}");
            }
            let state = hint(Hint::ResizeWindowState, s);
            for word in ["error.reason", "元に戻さない", "1 回だけ"] {
                assert!(state.contains(word), "{word}: {state}");
            }
            // 最小化は restore、最大化は人間に頼む (最小化で人に頼むと言わない。D-182)
            let (_, minimized) = state
                .split_once("minimized なら")
                .unwrap_or_else(|| panic!("minimized なら: {state}"));
            let (minimized, maximized) = minimized
                .split_once("maximized なら")
                .unwrap_or_else(|| panic!("maximized なら: {state}"));
            assert!(minimized.contains("restore"), "{minimized}");
            assert!(!minimized.contains("人間"), "{minimized}");
            assert!(maximized.contains("人間"), "{maximized}");
            let large = hint(Hint::ResizeTooLarge, s);
            // 上限は定数と結び付ける (RESIZE_MAX を変えたら文も直させる)
            let max = crate::script::RESIZE_MAX.to_string();
            for word in [max.as_str(), "validate", "dry_run", "物理"] {
                assert!(large.contains(word), "{word}: {large}");
            }
            // 要求を置いた後に消えた 12 は partial の前置きの後に読まれるので、「変えていない」と言わない
            let gone = hint(Hint::ResizeGoneAfterRequest, s);
            assert!(gone.starts_with("大きさの要求は置いた。"), "{gone}");
            assert!(!gone.contains("変えていない"), "{gone}");
            for word in ["windows", "打ち直さず"] {
                assert!(gone.contains(word), "{word}: {gone}");
            }
        }
        for h in [
            Hint::ResizeWindowState,
            Hint::ResizeTooLarge,
            Hint::ResizeDenied,
        ] {
            assert_eq!(hint(h, Surface::Cli), hint(h, Surface::Mcp), "{h:?}");
        }
    }

    /// minimize の文 (D-182): 要求を置く前の文はどれも最小化していないと言う。応答しない窓は送らなかった理由と
    /// 1 回だけの再試行を、要求の後に消えた 12 は打ち直さないことを書く (partial の前置きと食い違わない)。
    /// 許可されていない文は CLI と MCP で同じ
    #[test]
    fn minimize_hints_say_nothing_changed_and_next_steps() {
        for s in SURFACES {
            for h in [
                Hint::MinimizeNotFound,
                Hint::MinimizeDenied,
                Hint::MinimizeDisabled,
                Hint::MinimizeUserActive,
                Hint::MinimizeNotResponding,
            ] {
                assert!(hint(h, s).starts_with("窓は最小化していない。"), "{h:?}");
            }
            let hung = hint(Hint::MinimizeNotResponding, s);
            for word in ["応答していない", "重なり", "windows", "1 回だけ", "人間"] {
                assert!(hung.contains(word), "{word}: {hung}");
            }
            let disabled = hint(Hint::MinimizeDisabled, s);
            for word in ["無効", "ダイアログ", "人間"] {
                assert!(disabled.contains(word), "{word}: {disabled}");
            }
            let gone = hint(Hint::MinimizeGoneAfterRequest, s);
            assert!(gone.starts_with("最小化の要求は置いた。"), "{gone}");
            assert!(!gone.contains("最小化していない"), "{gone}");
            for word in ["windows", "打ち直さず", "minimized"] {
                assert!(gone.contains(word), "{word}: {gone}");
            }
        }
        assert_eq!(
            hint(Hint::MinimizeDenied, Surface::Cli),
            hint(Hint::MinimizeDenied, Surface::Mcp)
        );
        // CLI の文はコマンドの書き方、MCP の文は道具の名前で書く
        for h in [
            Hint::MinimizeNotFound,
            Hint::MinimizeGoneAfterRequest,
            Hint::MinimizeDisabled,
            Hint::MinimizeNotResponding,
        ] {
            assert!(hint(h, Surface::Cli).contains("`ai-cu windows`"), "{h:?}");
            assert!(!hint(h, Surface::Mcp).contains("ai-cu "), "{h:?}");
        }
    }

    /// restore の文 (D-182): 要求を置く前の文はどれも戻していないと言う。前面が別のアプリの 7 は人の作業中に窓を
    /// 出さない理由と、人間に頼むか端末か同じアプリが前面のときにやり直す次の手を書き、戻った後の focus に導く。
    /// 自分の minimize で前面が移っただけなら断らないことも書き、CLI は 1 つの操作列に、MCP は前の呼び出しに触れる (D-230)。
    /// 人が操作中の 10 は前面のことを言わない。要求の後に消えた 12 は打ち直さないことを書く
    #[test]
    fn restore_hints_say_nothing_changed_and_next_steps() {
        for s in SURFACES {
            for h in [
                Hint::RestoreNotFound,
                Hint::RestoreDenied,
                Hint::RestoreDisabled,
                Hint::RestoreUserActive,
                Hint::RestoreNotResponding,
                Hint::RestoreFrontElsewhere,
            ] {
                assert!(hint(h, s).starts_with("窓は戻していない。"), "{h:?}");
            }
            let front = hint(Hint::RestoreFrontElsewhere, s);
            for word in [
                "別のアプリ",
                "人間に窓を戻してもらう",
                "端末か同じアプリが前面",
                "1 回だけ",
                "foreground_is_host",
                "minimized",
                "focus",
            ] {
                assert!(front.contains(word), "{word}: {front}");
            }
            let own = match s {
                Surface::Cli => "1 つの操作列",
                Surface::Mcp => "前の呼び出し",
            };
            for word in ["前面が移っただけなら断らない", own] {
                assert!(front.contains(word), "{word}: {front}");
            }
            let active = hint(Hint::RestoreUserActive, s);
            assert!(!active.contains("前面にあり"), "{active}");
            let hung = hint(Hint::RestoreNotResponding, s);
            for word in ["応答していない", "重なり", "windows", "1 回だけ", "人間"] {
                assert!(hung.contains(word), "{word}: {hung}");
            }
            let gone = hint(Hint::RestoreGoneAfterRequest, s);
            assert!(gone.starts_with("戻す要求は置いた。"), "{gone}");
            assert!(!gone.contains("戻していない"), "{gone}");
            for word in ["windows", "打ち直さず", "minimized"] {
                assert!(gone.contains(word), "{word}: {gone}");
            }
        }
        assert_eq!(
            hint(Hint::RestoreDenied, Surface::Cli),
            hint(Hint::RestoreDenied, Surface::Mcp)
        );
        for h in [
            Hint::RestoreNotFound,
            Hint::RestoreGoneAfterRequest,
            Hint::RestoreDisabled,
            Hint::RestoreNotResponding,
            Hint::RestoreFrontElsewhere,
        ] {
            assert!(hint(h, Surface::Cli).contains("`ai-cu windows`"), "{h:?}");
            assert!(!hint(h, Surface::Mcp).contains("ai-cu "), "{h:?}");
        }
    }

    /// clipboard の文 (D-157): 人が操作中と開けなかった文は書き換えていないと言い、空にした文は言わない。置く順の
    /// 案内 (入力の前に置く) を人が操作中の文に、打ち直すのは clipboard の手だけを 2 つの失敗の文に書く
    #[test]
    fn clipboard_hints_say_what_changed_and_next_steps() {
        for s in SURFACES {
            let active = hint(Hint::ClipboardUserActive, s);
            assert!(
                active.starts_with("クリップボードは書き換えていない。"),
                "{active}"
            );
            for word in [
                "ai-cu 自身の入力の直後も含む",
                "入力の前に置く",
                "[clipboard, click 欄, key ctrl+v]",
                "3 秒以上の wait",
            ] {
                assert!(active.contains(word), "{word}: {active}");
            }
            let busy = hint(Hint::ClipboardBusy, s);
            assert!(
                busy.starts_with("クリップボードは書き換えていない。"),
                "{busy}"
            );
            let emptied = hint(Hint::ClipboardEmptied, s);
            assert!(!emptied.contains("書き換えていない"), "{emptied}");
            assert!(emptied.contains("元の中身は戻らない"), "{emptied}");
            for h in [busy, emptied] {
                for word in ["clipboard の手だけ", "前の手は打ち直さない"] {
                    assert!(h.contains(word), "{word}: {h}");
                }
            }
        }
        for h in [Hint::ClipboardBusy, Hint::ClipboardEmptied] {
            assert_eq!(hint(h, Surface::Cli), hint(h, Surface::Mcp), "{h:?}");
        }
        assert_eq!(Hint::ALL.len(), 89);
    }

    /// end_session の文 (D-252): どれも送る前なので、終了は知らせていないと言い、次の手を持つ。見つからない文は隠れた窓の
    /// 出し方を、断った文は人間が決めることと、別の手で終わらせないことを言う
    #[test]
    fn end_session_hints_say_nothing_sent_and_next_steps() {
        for s in SURFACES {
            for h in [
                Hint::EndSessionNotFound,
                Hint::EndSessionDenied,
                Hint::EndSessionUserActive,
            ] {
                assert!(hint(h, s).starts_with("終了は知らせていない。"), "{h:?}");
            }
            let missing = hint(Hint::EndSessionNotFound, s);
            for word in ["hwnd", "windows", "プロセスを開けなかった"] {
                assert!(missing.contains(word), "{word}: {missing}");
            }
            let denied = hint(Hint::EndSessionDenied, s);
            for word in [
                "許可か、終わらせてよいアプリかは人間が決める",
                "別の手で終わらせようとせず",
            ] {
                assert!(denied.contains(word), "{word}: {denied}");
            }
            let active = hint(Hint::EndSessionUserActive, s);
            for word in ["同じプロセス", "1 回だけ", "人間"] {
                assert!(active.contains(word), "{word}: {active}");
            }
            // 前面にあるのは名指しの窓とは限らない
            assert!(!active.contains("対象のウィンドウが前面にあり"), "{active}");
        }
        assert_eq!(
            hint(Hint::EndSessionDenied, Surface::Cli),
            hint(Hint::EndSessionDenied, Surface::Mcp)
        );
        assert!(
            hint(Hint::EndSessionNotFound, Surface::Cli)
                .contains("`ai-cu windows --include-hidden`")
        );
        let mcp = hint(Hint::EndSessionNotFound, Surface::Mcp);
        assert!(mcp.contains("include_hidden: true"), "{mcp}");
        assert!(!mcp.contains("ai-cu "), "{mcp}");
    }

    /// background_click の文 (D-260): 置く前の断りはどれも「押していない」で始まり、次の手を持つ。押下だけ置けた文は
    /// 「押していない」と言わず、押し直させない
    #[test]
    fn background_click_hints_say_not_pressed_and_next_steps() {
        for s in SURFACES {
            for (h, words) in [
                (
                    Hint::BackgroundClickNotFound,
                    &["hwnd", "windows", "置けなかった"][..],
                ),
                (
                    Hint::BackgroundClickDenied,
                    &["許可されていない", "人間に伝える"],
                ),
                (
                    Hint::BackgroundClickDisabled,
                    &["無効", "ダイアログ", "人間に聞く"],
                ),
                (
                    Hint::BackgroundClickUserActive,
                    &["前面にあり", "1 回だけ", "人間"],
                ),
                (
                    Hint::BackgroundClickMinimized,
                    &["restore", "前面を変えずに", "center を取り直して"],
                ),
                (
                    Hint::BackgroundClickNotResponding,
                    &["応答していない", "重なり", "1 回だけ"],
                ),
                (
                    Hint::BackgroundClickOutside,
                    &["center を取り直して", "タイトルバー", "枠"],
                ),
                (
                    Hint::BackgroundClickUnsupported,
                    &[
                        "other_process_child",
                        "dpi_scaled",
                        "繰り返さず",
                        "focus で前面にしてから click",
                    ],
                ),
            ] {
                let text = hint(h, s);
                assert!(text.starts_with("押していない。"), "{h:?}: {text}");
                for word in words {
                    assert!(text.contains(word), "{h:?} {word}: {text}");
                }
            }
            let down = hint(Hint::BackgroundClickDownOnly, s);
            assert!(!down.contains("押していない"), "{down}");
            for word in [
                "離しは置けなかった",
                "押し直さず",
                "撮るか find・text で読んで",
            ] {
                assert!(down.contains(word), "{word}: {down}");
            }
        }
        for h in [
            Hint::BackgroundClickDenied,
            Hint::BackgroundClickOutside,
            Hint::BackgroundClickUnsupported,
            Hint::BackgroundClickDownOnly,
        ] {
            assert_eq!(hint(h, Surface::Cli), hint(h, Surface::Mcp), "{h:?}");
        }
        for h in Hint::ALL {
            if format!("{h:?}").starts_with("BackgroundClick") {
                assert!(!hint(h, Surface::Mcp).contains("`ai-cu "), "{h:?}")
            }
        }
    }

    /// flash の文 (D-264): どれも送る前なので「点滅させていない」で始まり、次の手を持つ
    #[test]
    fn flash_hints_say_not_flashed_and_next_steps() {
        for s in SURFACES {
            for (h, words) in [
                (
                    Hint::FlashNotFound,
                    &["ウィンドウが無い", "windows", "hwnd を確かめる"][..],
                ),
                (Hint::FlashDenied, &["許可されていない", "人間に伝える"]),
                (
                    Hint::FlashNotResponding,
                    &["応答していない", "後からまとめて届く", "1 回だけ", "人間"],
                ),
            ] {
                let text = hint(h, s);
                assert!(text.starts_with("点滅させていない。"), "{h:?}: {text}");
                for word in words {
                    assert!(text.contains(word), "{h:?} {word}: {text}");
                }
                assert_eq!(
                    text.contains("`ai-cu "),
                    s == Surface::Cli && h != Hint::FlashDenied,
                    "{h:?}: {text}"
                );
            }
        }
        assert_eq!(
            hint(Hint::FlashDenied, Surface::Cli),
            hint(Hint::FlashDenied, Surface::Mcp)
        );
    }

    /// close、resize、minimize、restore、end_session、background_click の人が操作中の文 (D-172): 同じ操作列の ai-cu の入力の後は断らないと言い、
    /// 前の wait を勧めない。残る 10 の次の手 (入力を打ち直さずにその手だけを別の呼び出しで) を書く。CLI は直前の
    /// 呼び出しの後は始まる前に待つと言い、MCP は前の呼び出しの自分の入力も数えないと言う (D-186)
    #[test]
    fn close_and_resize_user_active_hints_exempt_own_input_in_same_script() {
        for s in SURFACES {
            for (h, head) in [
                (Hint::CloseUserActive, "何も閉じていない。"),
                (Hint::ResizeUserActive, "窓の大きさは変えていない。"),
                (Hint::MinimizeUserActive, "窓は最小化していない。"),
                (Hint::RestoreUserActive, "窓は戻していない。"),
                (Hint::EndSessionUserActive, "終了は知らせていない。"),
                (Hint::BackgroundClickUserActive, "押していない。"),
            ] {
                let text = hint(h, s);
                assert!(text.starts_with(head), "{h:?}: {text}");
                for word in ["3 秒以上の wait", "自身の入力の直後も含む"] {
                    assert!(!text.contains(word), "{h:?} {word}: {text}");
                }
                for word in ["人の入力が無ければ", "打ち直さず", "最初の入力の前"]
                {
                    assert!(text.contains(word), "{h:?} {word}: {text}");
                }
                // MCP は前の呼び出しの自分の入力も数えない (D-186)。CLI は呼び出しごとに別のプロセスなので
                // 別の呼び出しの入力を人の操作に数えるまま
                if s == Surface::Mcp {
                    for word in [
                        "前の呼び出しを含む",
                        "人の入力があった実行",
                        "retry_after_ms",
                    ] {
                        assert!(text.contains(word), "{h:?} {word}: {text}");
                    }
                    for word in [
                        "別の呼び出しの ai-cu の入力は人の操作に数える",
                        "直前の呼び出しから",
                    ] {
                        assert!(!text.contains(word), "{h:?} {word}: {text}");
                    }
                } else {
                    for word in [
                        "別の呼び出しの ai-cu の入力は人の操作に数える",
                        "直前の呼び出しから",
                    ] {
                        assert!(text.contains(word), "{h:?} {word}: {text}");
                    }
                    assert!(!text.contains("前の呼び出しを含む"), "{h:?}: {text}");
                }
            }
        }
    }

    /// 途中で前面が変わった (D-100): 途中まで送ったと言い、残りだけを送るよう勧め、全文の送り直しを止める
    #[test]
    fn target_changed_hint_says_partially_sent() {
        for s in SURFACES {
            let h = hint(Hint::TargetChanged, s);
            assert!(h.starts_with("途中まで送った。"), "{h}");
            assert!(!h.contains("何も送っていない"), "{h}");
            for word in ["pinned_pid", "残りだけを送る", "二重に入る"] {
                assert!(h.contains(word), "{word}: {h}");
            }
        }
    }

    /// 押したままの間に前面が変わった (D-189): 途中まで送ったと言い、key_down を足して送るよう案内し、
    /// 「残りだけを送る」と言わない。押したままの一文は呼ばれ方に依らず、離したキーの名前を並べる
    #[test]
    fn target_changed_held_hint_points_to_key_down() {
        for s in SURFACES {
            let h = hint(Hint::TargetChangedHeld, s);
            assert!(h.starts_with("途中まで送った。"), "{h}");
            for word in ["pinned_pid", "key_down を足して", "二重に入る"] {
                assert!(h.contains(word), "{word}: {h}");
            }
            assert!(!h.contains("残りだけを送る"), "{h}");
            // 離したかは頭の一文だけが言う (D-268)
            assert!(!h.contains("離した"), "{h}");
        }
        let note = held_keys_released_note(&["enter".to_string(), "a".to_string()], false, false);
        assert!(note.starts_with("押したままは途切れた (後始末で離した: enter, a)。"));
        assert!(note.ends_with(HELD_KEYS_RELEASED_NOTE), "{note}");
        assert!(note.contains("key_down を足して"), "{note}");
        assert!(!note.contains("残りだけを送る"), "{note}");
        // 残りに key_repeat があれば、数え方の一文を後ろに足すだけ (D-256)
        assert_eq!(
            held_keys_released_note(&["enter".to_string(), "a".to_string()], true, false),
            format!("{note}{KEY_REPEAT_LEFT_NOTE}")
        );
        // 前面が管理者権限の窓なら (D-265)、前半だけが替わり、後半 (続け方と数え方) は同じ
        let dropped = held_keys_released_note(&["enter".to_string(), "a".to_string()], true, true);
        assert!(
            dropped.contains("届いていないことがある: enter, a。"),
            "{dropped}"
        );
        assert!(!dropped.contains("後始末で離した"), "{dropped}");
        assert!(dropped.contains("管理者権限"), "{dropped}");
        assert!(
            dropped.ends_with(&format!("{HELD_KEYS_RELEASED_NOTE}{KEY_REPEAT_LEFT_NOTE}")),
            "{dropped}"
        );
        // key_up の後で押し直す分の key_repeat は、足す key_down の続きではないので減らさせない
        assert!(
            KEY_REPEAT_LEFT_NOTE.contains("key_up より前に無ければ減らさない"),
            "{KEY_REPEAT_LEFT_NOTE}"
        );
    }

    /// ドラッグの途中で断られた (D-132): 途中まで送ったと言い、断った点、離したこと、rect の読み直し、歩幅の目安、
    /// 新しい始点で作ること、窓の外へ運ぶときの手、組み直しの上限を書く。歩幅の引数は呼ばれ方で書き分ける
    #[test]
    fn drag_guard_midway_hint_has_required_parts() {
        for s in SURFACES {
            let h = hint(Hint::DragGuardMidway, s);
            assert!(h.starts_with("途中まで送った"), "{h}");
            assert!(!h.contains("何も送っていない"), "{h}");
            for word in [
                "error.detail.point",
                "windows",
                "rect",
                "離し",
                "半分",
                "50 ms",
                "送り直さず",
                "新しい始点",
                "1 回だけ",
                "人間",
                "書き換えない",
                "ガードの回避ではない",
                // 途中の点の断りはモニターの隙間とカーソルの動く範囲の外でもありうる (D-151)
                "モニターの隙間",
                "カーソルの動く範囲",
                "error.reason",
                "error.detail.clip",
            ] {
                assert!(h.contains(word), "{word}: {h}");
            }
        }
        let cli = hint(Hint::DragGuardMidway, Surface::Cli);
        assert!(cli.contains("--steps"), "{cli}");
        assert!(cli.contains("--duration-ms"), "{cli}");
        let mcp = hint(Hint::DragGuardMidway, Surface::Mcp);
        assert!(mcp.contains("steps"), "{mcp}");
        assert!(mcp.contains("duration_ms"), "{mcp}");
    }

    /// target と違う窓で断られたドラッグの途中 (D-226): 窓は許可済みなので「許可」の話をせず、
    /// target の窓の上を通す経路と、target を外さないことを書く
    #[test]
    fn drag_target_midway_hint_speaks_of_target_not_permission() {
        for (s, steps) in [(Surface::Cli, "`--steps`"), (Surface::Mcp, "(steps を")] {
            let h = hint(Hint::DragTargetMidway, s);
            assert!(h.starts_with("途中まで送った"), "{h}");
            assert!(!h.contains("許可"), "{h}");
            for word in [
                "error.detail.window",
                "error.detail.point",
                "離し",
                "rect を読み直す",
                "半分以下",
                steps,
                "送り直さず",
                "どれも target の窓になる経路",
                "target を外したり書き換えたりしない",
                "1 回だけ",
            ] {
                assert!(h.contains(word), "{word}: {h}");
            }
        }
    }

    /// drag の離す直前のキーが断られた (D-239): 途中まで送ったこと、終点で離したこと、ドロップとして働きうること、
    /// 理由 (error.code) ごとの次の手、target を外さないこと、やり直しの上限を書く
    #[test]
    fn drag_keys_midway_hint_has_required_parts() {
        for s in SURFACES {
            let h = hint(Hint::DragKeysMidway, s);
            assert!(h.starts_with("途中まで送った"), "{h}");
            assert!(!h.contains("何も送っていない"), "{h}");
            for word in [
                "keys_before_release",
                "ドロップとして働いた可能性",
                "終点で離した",
                "error.fix",
                "1 回だけ",
                "target を外したり書き換えたりしない",
                "時間切れ",
                "foreground_guard",
                "policy_denied なら、前面のフォーカスがパスワード欄なので、focus ややり直しでは変わらない",
            ] {
                assert!(h.contains(word), "{word}: {h}");
            }
        }
        let mcp = hint(Hint::DragKeysMidway, Surface::Mcp);
        assert!(!mcp.contains("ai-cu "), "{mcp}");
    }

    /// 前面が管理者権限の窓のときの 4 と 8 の文 (D-268): 元の文の離しの句はちょうど 1 回あり、そこだけが替わる
    #[test]
    fn drag_keys_release_dropped_hint_replaces_only_release_phrase() {
        for s in SURFACES {
            let base = hint(Hint::DragKeysMidway, s);
            assert_eq!(base.matches(DRAG_KEYS_RELEASED).count(), 1, "{base}");
            let (before, after) = base.split_once(DRAG_KEYS_RELEASED).unwrap();
            let h = drag_keys_release_dropped_hint(s);
            assert!(h.starts_with(before) && h.ends_with(after), "{h}");
            assert!(!h.contains("終点で離した"), "{h}");
            for word in ["管理者権限", "届いていないことがある", "1 回押して離して"]
            {
                assert!(h.contains(word), "{word}: {h}");
            }
        }
        let mcp = drag_keys_release_dropped_hint(Surface::Mcp);
        assert!(!mcp.contains("ai-cu "), "{mcp}");
    }

    /// 前面が管理者権限の窓 (D-265): CLI と MCP で同じ文。押す前は何も送っていないと言い、押したままの間は、
    /// 途中まで送ったことと、離しも届いていないことがあるのを言う。どちらも人に別の窓を前面にしてもらう
    #[test]
    fn elevated_front_hints_are_same_on_both_surfaces() {
        for h in [Hint::ElevatedFront, Hint::ElevatedFrontMidway] {
            assert_eq!(hint(h, Surface::Cli), hint(h, Surface::Mcp), "{h:?}");
        }
        let front = hint(Hint::ElevatedFront, Surface::Cli);
        assert!(front.starts_with("何も送っていない。"), "{front}");
        for word in [
            "error.detail.window",
            "座標や対象を変えても",
            "人間",
            "別の窓",
        ] {
            assert!(front.contains(word), "{word}: {front}");
        }
        let midway = hint(Hint::ElevatedFrontMidway, Surface::Cli);
        assert!(midway.starts_with("途中まで送った。"), "{midway}");
        for word in [
            "離す入力も届いていない",
            "人間",
            "別の窓",
            "1 回押して離して",
        ] {
            assert!(midway.contains(word), "{word}: {midway}");
        }
        // detail.window は点の下の窓のことがあるので、管理者権限の窓として指さない
        assert!(!midway.contains("error.detail.window"), "{midway}");
    }

    /// モニターの隙間と ClipCursor の範囲の外 (D-151): CLI と MCP で同じ文。隙間は何も送っていないと言い、
    /// 範囲の外は 7 と 6 が共有するので「7 なら」と限って言う。どちらも寄せられることと選び直しを書く
    #[test]
    fn off_monitor_and_cursor_clipped_hints_are_same_on_both_surfaces() {
        for h in [Hint::OffMonitor, Hint::CursorClipped] {
            assert_eq!(hint(h, Surface::Cli), hint(h, Surface::Mcp), "{h:?}");
        }
        let gap = hint(Hint::OffMonitor, Surface::Cli);
        assert!(gap.starts_with("何も送っていない。"), "{gap}");
        for word in ["隙間", "寄せる", "選び直す"] {
            assert!(gap.contains(word), "{word}: {gap}");
        }
        let clip = hint(Hint::CursorClipped, Surface::Cli);
        assert!(!clip.starts_with("何も送っていない"), "{clip}");
        for word in [
            "(error.detail.clip)",
            "範囲の中の点",
            "人間",
            "7 なら何も送っていない",
            // 6 が drag の途中で起きたときの手 (道具の名前は書かない)
            "6 で drag の途中なら",
            "窓の矩形を読み直してから組み直す",
        ] {
            assert!(clip.contains(word), "{word}: {clip}");
        }
    }

    /// 題名での名指しの拒否 (D-152): 検証は呼ばれ方を知らないので、CLI と MCP で同じ 1 つの定数を返す。
    /// title を外せば通る手と、close は人間に撮影の許可を頼む手と、fix をそのまま伝えることを書く
    #[test]
    fn title_naming_hint_is_one_text_on_both_surfaces() {
        assert_eq!(
            hint(Hint::TitleNamingDenied, Surface::Cli),
            TITLE_NAMING_HINT
        );
        assert_eq!(
            hint(Hint::TitleNamingDenied, Surface::Mcp),
            TITLE_NAMING_HINT
        );
        for word in [
            "process だけ",
            "title は null",
            "flash",
            "close",
            "人間",
            "error.fix",
        ] {
            assert!(TITLE_NAMING_HINT.contains(word), "{word}");
        }
        assert!(!TITLE_NAMING_HINT.contains("ai-cu"), "{TITLE_NAMING_HINT}");
        assert!(!TITLE_NAMING_HINT.contains("--"), "{TITLE_NAMING_HINT}");
    }

    /// 14 の既定の文 (D-066): CLI と MCP で同じ文で、コマンド名を含まず、何も送っていないと言い切らない
    #[test]
    fn desktop_unavailable_hint_is_same_on_both_surfaces_without_command_names() {
        let mcp = default_hint(ErrorKind::DesktopUnavailable, Surface::Mcp);
        assert_eq!(
            mcp,
            default_hint(ErrorKind::DesktopUnavailable, Surface::Cli)
        );
        assert!(!mcp.contains("ai-cu "), "{mcp}");
        assert!(!mcp.contains("--"), "{mcp}");
        assert!(mcp.contains("executed が無ければ"), "{mcp}");
        assert!(mcp.contains("再試行しても直らない"), "{mcp}");
        // ロック中でも使える操作に wait_for だけの操作列 (D-068) と find だけの操作列 (D-254) を含める
        assert!(mcp.contains("wait_for か find だけの操作列"), "{mcp}");
    }

    /// 15 の既定の文 (D-068): CLI と MCP で同じ文で、コマンド名を含まない。何も送っていないこと、同じ条件で
    /// 繰り返し待たないこと、状態と条件を見直すことを書く
    #[test]
    fn wait_timeout_hint_is_same_on_both_surfaces_without_command_names() {
        let mcp = default_hint(ErrorKind::WaitTimeout, Surface::Mcp);
        assert_eq!(mcp, default_hint(ErrorKind::WaitTimeout, Surface::Cli));
        assert_eq!(mcp, ErrorKind::WaitTimeout.hint());
        assert!(!mcp.contains("ai-cu "), "{mcp}");
        assert!(!mcp.contains("--"), "{mcp}");
        assert!(mcp.contains("何も送っていない"), "{mcp}");
        assert!(mcp.contains("繰り返し待たない"), "{mcp}");
        assert!(mcp.contains("executed"), "{mcp}");
        for word in ["windows", "find", "text", "shot"] {
            assert!(mcp.contains(word), "{word}: {mcp}");
        }
    }

    /// 前面の待ちの 15 の文 (D-167、D-190、D-248): 2 つの面は同じ始まり (D-167 の文) を持つ。15 の既定の文とは違い、
    /// 人の操作の待ちに限って待ち直しを許し、windows で前面を確かめることと、前面にする回り道をしないことを書く。
    /// 後ろの 1 文は、前面になるのを待っているときに限って、この待ちだけを裏で長く待つ道を面ごとの書き方で言う:
    /// CLI は `--retry-for-ms`、MCP は guide の節 wait_for (コマンドの書き方は出さない)
    #[test]
    fn foreground_wait_hint_says_how_to_wait_long_per_surface() {
        // D-167 の文の全文。後ろの 1 文を直しても、ここは変えない
        const COMMON: &str = "対象の窓が時間内に前面にならなかった (absent なら前面のままだった)。何も送っていない。人に対象の窓を前面にしてもらうのを待っているなら、同じ条件で待ち直してよい (人の操作の待ちは「同じ条件で繰り返し待たない」の例外)。待ち直す前に、人に頼んだかと、windows の foreground で今の前面を確かめる (対象が開いたダイアログが前面なら、windows ではダイアログが foreground になるが、この待ちは前面と数える)。前面にしようとして click、Alt+Tab、他のツールを使わない";
        let cli = hint(Hint::ForegroundWait, Surface::Cli);
        let mcp = hint(Hint::ForegroundWait, Surface::Mcp);
        assert_eq!(cli, FOREGROUND_WAIT_HINT);
        let added = |h: &'static str| {
            assert_ne!(h, ErrorKind::WaitTimeout.hint());
            for word in [
                "何も送っていない",
                "待ち直してよい",
                "windows",
                "foreground",
                "ダイアログ",
            ] {
                assert!(h.contains(word), "{word}: {h}");
            }
            let added = h.strip_prefix(COMMON).unwrap_or_else(|| panic!("{h}"));
            for word in ["前面になるのを待って", "この待ちだけ", "裏"] {
                assert!(added.contains(word), "{word}: {h}");
            }
            added
        };
        let (cli, mcp) = (added(cli), added(mcp));
        for word in ["--retry-for-ms", "`ai-cu guide --section wait_for`"] {
            assert!(cli.contains(word), "{word}: {cli}");
            assert!(!mcp.contains(word), "{word}: {mcp}");
        }
        for word in ["section: \"wait_for\"", "呼び出しの制限時間"] {
            assert!(mcp.contains(word), "{word}: {mcp}");
            assert!(!cli.contains(word), "{word}: {cli}");
        }
        for word in ["ai-cu", "--"] {
            assert!(!mcp.contains(word), "{word}: {mcp}");
        }
    }

    /// 窓の外の region の 12 の文 (D-178): CLI と MCP で同じ文で、コマンドの書き方を含まない。何も撮っていないこと、
    /// region が画面の座標で窓に収まる必要があること、作り直す元の error.detail.window.rect と find を書く
    #[test]
    fn region_outside_window_hint_is_same_on_both_surfaces() {
        let mcp = hint(Hint::RegionOutsideWindow, Surface::Mcp);
        assert_eq!(mcp, hint(Hint::RegionOutsideWindow, Surface::Cli));
        assert_eq!(mcp, REGION_OUTSIDE_WINDOW_HINT);
        assert_ne!(mcp, ErrorKind::WindowNotFound.hint());
        assert!(!mcp.contains("ai-cu"), "{mcp}");
        assert!(!mcp.contains("--"), "{mcp}");
        for word in [
            "何も撮っていない",
            "画面の座標",
            "error.detail.window.rect",
            "find",
        ] {
            assert!(mcp.contains(word), "{word}: {mcp}");
        }
    }

    /// scroll の until の 15 の文 (D-255): CLI と MCP で同じ文で、コマンドの書き方を含まない。回した後にも返るので、
    /// 「何も送っていない」は 0 ノッチのときに限って言い、そのまま打ち直さないことと、理由ごとの見直す所を書く
    #[test]
    fn scroll_until_hint_is_same_on_both_surfaces_and_covers_each_reason() {
        let mcp = hint(Hint::ScrollUntil, Surface::Mcp);
        assert_eq!(mcp, hint(Hint::ScrollUntil, Surface::Cli));
        assert_ne!(mcp, ErrorKind::WaitTimeout.hint());
        assert!(!mcp.contains("ai-cu"), "{mcp}");
        assert!(!mcp.contains("--"), "{mcp}");
        assert_eq!(mcp.matches("何も送っていない").count(), 1, "{mcp}");
        for word in [
            "error.detail.clicks_sent",
            "0 なら何も送っていない",
            "そのまま打ち直さず",
            "find か shot",
            crate::error::reason::LIMIT_REACHED,
            crate::error::reason::NOT_MOVING,
            "timeout なら timeout_ms",
            "null",
        ] {
            assert!(mcp.contains(word), "{word}: {mcp}");
        }
    }

    /// 画面の待ちの 15 の文 (D-081): CLI と MCP で同じ文で、コマンド名を含まない。15 の既定の文 (wait_for 向け)
    /// とは違う文で、何も送っていないこと、繰り返し待たないこと、region と threshold の手、基準の注意を書く
    #[test]
    fn screen_wait_hint_is_same_on_both_surfaces_without_command_names() {
        let mcp = hint(Hint::ScreenWait, Surface::Mcp);
        assert_eq!(mcp, hint(Hint::ScreenWait, Surface::Cli));
        assert_eq!(mcp, SCREEN_WAIT_HINT);
        assert_ne!(mcp, ErrorKind::WaitTimeout.hint());
        assert!(!mcp.contains("ai-cu"), "{mcp}");
        assert!(!mcp.contains("--"), "{mcp}");
        for word in [
            "何も送っていない",
            "繰り返し待たない",
            "executed",
            "shot",
            "region",
            "threshold",
            "基準",
        ] {
            assert!(mcp.contains(word), "{word}: {mcp}");
        }
    }

    /// 16 の既定の文 (D-113): 終了コード 16 と `input_busy`、CLI と MCP で同じ文で、空でなく、コマンドの書き方を
    /// 含まない (文に「別の ai-cu (」を含むので、`mcp_hints_never_mention_cli_syntax` と同じく「ai-cu 」の後ろが
    /// 英字でないことで見る)。何も送っていないこと、1 回だけやり直すこと、続くなら人に確かめることを書く。
    /// 人が TUI を開いている間も 16 になるので (D-147)、それも書く
    #[test]
    fn input_busy_exit_code_and_hint() {
        assert_eq!(ErrorKind::InputBusy.exit_code(), 16);
        assert_eq!(ErrorKind::InputBusy.code(), "input_busy");
        let mcp = default_hint(ErrorKind::InputBusy, Surface::Mcp);
        let cli = default_hint(ErrorKind::InputBusy, Surface::Cli);
        assert_eq!(mcp, cli);
        assert_eq!(cli, ErrorKind::InputBusy.hint());
        assert!(!mcp.is_empty());
        let subcommand = mcp
            .match_indices("ai-cu ")
            .any(|(i, m)| mcp[i + m.len()..].starts_with(|c: char| c.is_ascii_alphabetic()));
        assert!(!subcommand, "{mcp}");
        assert!(!mcp.contains("`ai-cu"), "{mcp}");
        assert!(!mcp.contains("--"), "{mcp}");
        for word in ["何も送っていない", "別の ai-cu", "1 回だけ", "人間", "TUI"] {
            assert!(mcp.contains(word), "{word}: {mcp}");
        }
    }

    /// 13 (text の要素が無い) の hint は、name の比べ方と完全一致の欄の両方を言う (D-195)。CLI の文は
    /// `ErrorKind::hint`、MCP の文は `default_hint`
    #[test]
    fn element_not_found_hint_names_both_name_filters() {
        for s in SURFACES {
            let h = default_hint(ErrorKind::ElementNotFound, s);
            assert!(h.starts_with("何もしていない"), "{h}");
            assert!(h.contains("name は部分一致 (大文字小文字を無視)"), "{h}");
            assert!(h.contains("name_exact は完全一致"), "{h}");
        }
        assert_eq!(
            default_hint(ErrorKind::ElementNotFound, Surface::Cli),
            ErrorKind::ElementNotFound.hint()
        );
    }

    #[test]
    fn window_not_found_hint_fits_find_and_text_and_shot_after_action() {
        // 12 は撮影 (D-053) だけでなく find / text (D-054) からも返る。撮影に限った言い方をせず、
        // 操作の後の撮影で返ったときに「何もしていない」と誤らない
        for s in SURFACES {
            let h = default_hint(ErrorKind::WindowNotFound, s);
            assert!(!h.contains("撮る対象"), "{h}");
            assert!(!h.starts_with("何もしていない"), "{h}");
            assert!(h.contains("撮影も読み取りもしていない"), "{h}");
            assert!(h.contains("それより前の操作は済んでいる"), "{h}");
            // cloaked の窓も見つからない。落ちたと決める前に読む先を言う (D-257)
            assert!(h.contains("hidden_windows"), "{h}");
            assert!(h.contains("落ちたと決めない"), "{h}");
        }
        // 操作列の途中の find からも返る (D-254)
        let cli = default_hint(ErrorKind::WindowNotFound, Surface::Cli);
        assert!(
            cli.contains("操作列の `screenshot` か `find` なら"),
            "{cli}"
        );
        let mcp = default_hint(ErrorKind::WindowNotFound, Surface::Mcp);
        assert!(mcp.contains("run の screenshot か find なら"), "{mcp}");
        // 隠れた窓の読み方は、面ごとの書き方で言う (D-257)
        assert!(cli.contains("`ai-cu windows --include-hidden`"), "{cli}");
        assert!(mcp.contains("windows の include_hidden: true"), "{mcp}");
        assert!(!mcp.contains("--include-hidden"), "{mcp}");
    }
}
