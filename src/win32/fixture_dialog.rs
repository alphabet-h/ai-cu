//! 実機テスト専用の OS のダイアログ (D-232)。自プロセスの別スレッドで親なしの `MessageBoxW` を出し、`close` で閉じる箱
//! (OK+キャンセル) と残る箱 (はい+いいえ) を作る。製品の経路からは使わない。
//!
//! 入力は送らず、前面化も頼まない (`MB_SETFOREGROUND` を付けない)。残った箱は `Drop` が、自分の箱であることを
//! 読み直してから、キャンセルか「いいえ」に当たる `WM_COMMAND` を置いて片付ける。

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDCANCEL, IDNO, MB_OKCANCEL, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE, MessageBoxW,
    PostMessageW, WM_COMMAND,
};

use super::{wide, window};
use crate::device::WindowPresence;

/// 箱が見えるまでと、片付けた箱のスレッドが終わるまでの待ちの上限
const DIALOG_TIMEOUT: Duration = Duration::from_secs(5);
/// 待ちの間の読み直しの間隔
const DIALOG_POLL: Duration = Duration::from_millis(20);
/// OS のダイアログのクラス
const DIALOG_CLASS: &str = "#32770";
/// 箱の本文 (題名は呼び出し側が決める)
const DIALOG_TEXT: &str = "ai-cu の実機テストの箱。自動で閉じるので触らない";

/// 箱のボタンの組
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogButtons {
    /// OK とキャンセル。`WM_CLOSE` で閉じる
    OkCancel,
    /// はいといいえ。キャンセルに当たるボタンが無く、`WM_CLOSE` では残る
    YesNo,
}

impl DialogButtons {
    fn style(self) -> MESSAGEBOX_STYLE {
        match self {
            DialogButtons::OkCancel => MB_OKCANCEL,
            DialogButtons::YesNo => MB_YESNO,
        }
    }

    /// 片付けるときに押したことにするボタンの ID
    fn dismiss_id(self) -> MESSAGEBOX_RESULT {
        match self {
            DialogButtons::OkCancel => IDCANCEL,
            DialogButtons::YesNo => IDNO,
        }
    }
}

/// 別スレッドで開いている `MessageBoxW` の箱。drop で片付ける
pub struct FixtureDialog {
    /// 箱の窓。見つける前は 0
    hwnd: usize,
    title: String,
    buttons: DialogButtons,
    thread: Option<JoinHandle<MESSAGEBOX_RESULT>>,
    /// 終わったスレッドから受け取った `MessageBoxW` の戻り値
    result: Option<MESSAGEBOX_RESULT>,
}

impl FixtureDialog {
    /// 題名 `title` の箱を開き、見えるまで (最大 5 秒) 待つ。`title` は一意にする (箱を題名の完全一致で探す)
    pub fn open(title: &str, buttons: DialogButtons) -> Result<FixtureDialog, String> {
        let (text, caption) = (wide(DIALOG_TEXT), wide(title));
        let style = buttons.style();
        let thread = std::thread::Builder::new()
            .name("fixture-dialog".into())
            .spawn(move || {
                // SAFETY: text と caption は NUL 終端の UTF-16 で、このクロージャが持ち主なので、MessageBoxW が戻るまで
                // 生きている。親は無し (null)。
                unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), style) }
            })
            .map_err(|e| format!("箱のスレッドを立てられない: {e}"))?;
        // 先に持ち主を作る。見つけられずに Err で抜けても、Drop が遅れて出た箱を探して片付ける
        let mut dialog = FixtureDialog {
            hwnd: 0,
            title: title.to_owned(),
            buttons,
            thread: Some(thread),
            result: None,
        };
        let start = Instant::now();
        loop {
            if let Some(h) = dialog.find() {
                dialog.hwnd = h;
                return Ok(dialog);
            }
            if let Some(r) = dialog.wait_result(Duration::ZERO) {
                return Err(format!("箱が見える前に MessageBoxW が {r} で戻った"));
            }
            if start.elapsed() >= DIALOG_TIMEOUT {
                return Err(format!("箱が {DIALOG_TIMEOUT:?} 以内に見えない"));
            }
            std::thread::sleep(DIALOG_POLL);
        }
    }

    pub fn hwnd(&self) -> usize {
        self.hwnd
    }

    /// 箱のスレッドが終わるのを `timeout` まで待ち、`MessageBoxW` の戻り値を返す。まだ開いていれば None
    /// (`Duration::ZERO` なら待たずに読む)。スレッドが panic で終わったときも None
    pub fn wait_result(&mut self, timeout: Duration) -> Option<i32> {
        if self.wait_finished(timeout)
            && let Some(t) = self.thread.take()
        {
            self.result = t.join().ok();
        }
        self.result
    }

    /// スレッドが終わるのを `timeout` まで待つ。戻り値は終わったか。join はしないので固まらない
    fn wait_finished(&self, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            if self.thread.as_ref().is_none_or(JoinHandle::is_finished) {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(DIALOG_POLL);
        }
    }

    /// 自分の箱 (見えていて `is_own` を満たす窓) を探す
    fn find(&self) -> Option<usize> {
        window::top_level_hwnds().into_iter().find(|&h| {
            window::presence_of(h, std::process::id()) == WindowPresence::Visible && self.is_own(h)
        })
    }

    /// `hwnd` が今も自分の箱か (自プロセスの pid、クラス、題名の完全一致)
    fn is_own(&self, hwnd: usize) -> bool {
        window::describe(hwnd).is_some_and(|w| {
            w.info.pid == std::process::id()
                && w.info.class == DIALOG_CLASS
                && w.info.title == self.title
        })
    }
}

impl Drop for FixtureDialog {
    fn drop(&mut self) {
        if self.wait_finished(Duration::ZERO) {
            return;
        }
        // 開くときに見つけられなかった (hwnd が 0) なら、遅れて出た箱をもう一度だけ探す
        let target = if self.hwnd == 0 {
            self.find()
        } else {
            Some(self.hwnd).filter(|&h| self.is_own(h))
        };
        if let Some(h) = target {
            // SAFETY: 直前に自分の箱と確かめたハンドルの値と、ボタンの ID (上位の通知コードは BN_CLICKED の 0) を渡す
            // だけ。lParam は 0 でポインタを渡さない。確かめた後に箱が閉じていれば普通は失敗して 0 が返る (直後の消滅と
            // ハンドルの再利用の競合は残る)。どちらでもメモリは参照しない。
            unsafe { PostMessageW(h as HWND, WM_COMMAND, self.buttons.dismiss_id() as usize, 0) };
        }
        if !self.wait_finished(DIALOG_TIMEOUT) {
            // join すると固まるので、スレッドを切り離して戻る (箱はプロセスの終わりで消える)
            eprintln!(
                "FIXTURE 箱 (片付けた窓 {target:#x?}。None は見つからない) が {DIALOG_TIMEOUT:?} 以内に閉じない。スレッドを残して続ける"
            );
        }
    }
}
