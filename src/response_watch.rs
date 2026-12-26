//! 操作列のあいだ、窓が応答しなかった区間を測る (D-245)。裏のスレッドが短い間隔で問い合わせを繰り返し、
//! 時間切れが続く間を 1 つの区間につなぐ。ここは Win32 に触れない部分で、集計 (純粋) とスレッドの寿命だけを持ち、
//! 問い合わせは閉包で受け取る。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

/// 問い合わせの間隔
pub const PROBE_INTERVAL_MS: u64 = 15;
/// 返す区間の数の上限。超えた分は `WatchOutcome::omitted` に数だけ残す
pub const MAX_GAPS: usize = 100;

/// 問い合わせ 1 回の答え
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// 応答した
    Responded,
    /// 上限まで待っても返らなかった
    TimedOut,
    /// 確かめられなかった (時間切れ以外の失敗)。応答したとも固まったとも読まない
    Unknown,
    /// 窓が壊れたと分かった
    Gone,
}

/// 応答しなかった区間 1 つ。時刻は見張りの始まりからの ms
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gap {
    /// 答えが返らなかった最初の問い合わせを送った時刻
    pub at_ms: u64,
    /// 送ってから答えが返るまで。返らなければ、見張りの終わりか窓が消えた時点まで
    pub duration_ms: u64,
    /// 見張りの間に答えが返ったか
    pub recovered: bool,
}

/// 見張りの結果
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WatchOutcome {
    /// 見張った長さ
    pub watched_ms: u64,
    /// 応答したか時間切れになった問い合わせの数。0 なら測れていない
    pub probes: u64,
    /// 1 回の答えに掛かった一番長い時間 (しきい値以下でも、`omitted` に入った区間でも)
    pub longest_ms: u64,
    /// しきい値を超えた区間。古い順に `MAX_GAPS` 件まで
    pub unresponsive: Vec<Gap>,
    /// 上限を超えて省いた区間の数
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted: usize,
    /// 窓が消えて見張りが終わった時刻
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_at_ms: Option<u64>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// 答えの列を区間にまとめる (時計もスレッドも持たない)
#[derive(Debug)]
pub struct Tracker {
    threshold_ms: u64,
    /// 時間切れが続いている区間の始まり
    open_at_ms: Option<u64>,
    /// `watched_ms` だけは `finish` で入れる
    outcome: WatchOutcome,
}

impl Tracker {
    pub fn new(threshold_ms: u64) -> Self {
        Tracker {
            threshold_ms,
            open_at_ms: None,
            outcome: WatchOutcome::default(),
        }
    }

    /// 答え 1 つを足す。窓が消えた後のものは無視する
    pub fn record(&mut self, sent_ms: u64, done_ms: u64, answer: Answer) {
        if self.is_lost() {
            return;
        }
        match answer {
            Answer::Responded => {
                self.outcome.probes += 1;
                let from = self.open_at_ms.take().unwrap_or(sent_ms);
                self.close(from, done_ms, true);
            }
            Answer::TimedOut => {
                self.outcome.probes += 1;
                self.open_at_ms.get_or_insert(sent_ms);
            }
            Answer::Unknown => {}
            Answer::Gone => {
                self.outcome.lost_at_ms = Some(done_ms);
                if let Some(from) = self.open_at_ms.take() {
                    self.close(from, done_ms, false);
                }
            }
        }
    }

    /// 見張りの終わり `end_ms` が決まった後に返った答えを足す。終わりをまたいだ応答と時間切れは「終わりの時点で
    /// 返っていない」とし、開いた区間として `finish` に渡す。またいだ残りの答えと、終わり以後に送ったものは捨てる
    pub fn record_at_end(&mut self, sent_ms: u64, done_ms: u64, answer: Answer, end_ms: u64) {
        if sent_ms >= end_ms {
            return;
        }
        if done_ms <= end_ms {
            self.record(sent_ms, done_ms, answer);
        } else if matches!(answer, Answer::Responded | Answer::TimedOut) {
            self.record(sent_ms, done_ms, Answer::TimedOut);
        }
    }

    /// 窓が消えたか
    pub fn is_lost(&self) -> bool {
        self.outcome.lost_at_ms.is_some()
    }

    /// 開いた区間を `end_ms` で閉じて、結果にする
    pub fn finish(mut self, end_ms: u64) -> WatchOutcome {
        if let Some(from) = self.open_at_ms.take() {
            self.close(from, end_ms, false);
        }
        self.outcome.watched_ms = self.outcome.lost_at_ms.unwrap_or(end_ms);
        self.outcome
    }

    fn close(&mut self, from_ms: u64, to_ms: u64, recovered: bool) {
        let duration_ms = to_ms.saturating_sub(from_ms);
        self.outcome.longest_ms = self.outcome.longest_ms.max(duration_ms);
        if duration_ms <= self.threshold_ms {
            return;
        }
        if self.outcome.unresponsive.len() < MAX_GAPS {
            self.outcome.unresponsive.push(Gap {
                at_ms: from_ms,
                duration_ms,
                recovered,
            });
        } else {
            self.outcome.omitted += 1;
        }
    }
}

/// 動いている見張り。`finish` で終わらせて結果を受け取る。捨てるだけでも見張りは終わる
pub trait ResponseWatch {
    fn finish(self: Box<Self>) -> WatchOutcome;
}

/// スレッドと呼ぶ側が分け合う状態。問い合わせの間は錠を持たない
#[derive(Debug)]
struct Shared {
    /// `finish` が取り出す
    tracker: Option<Tracker>,
    /// 見張りの終わりの時刻。入っていれば、スレッドは次を問い合わせずに終わる
    end_ms: Option<u64>,
    /// 最後に答えを受け取った時刻
    last_done_ms: u64,
}

/// 毒の入った Mutex も読み続ける (見張りの失敗で実行を落とさない)
fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn since_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// 裏のスレッドで問い合わせを繰り返す見張り。`finish` でも `Drop` でも、返った時にはスレッドが終わっている
/// (掛かるのは、問い合わせ 1 回か間隔 1 つ分まで)
#[derive(Debug)]
pub struct Watcher {
    started: Instant,
    shared: Arc<Mutex<Shared>>,
    handle: Option<JoinHandle<()>>,
}

impl Watcher {
    /// 見張りを始める。時刻の起点はこの呼び出しの頭
    pub fn spawn(
        threshold_ms: u64,
        probe: impl FnMut() -> Answer + Send + 'static,
    ) -> std::io::Result<Watcher> {
        let started = Instant::now();
        let shared = Arc::new(Mutex::new(Shared {
            tracker: Some(Tracker::new(threshold_ms)),
            end_ms: None,
            last_done_ms: 0,
        }));
        let thread_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("ai-cu-response-watch".into())
            .spawn(move || watch_loop(started, &thread_shared, probe))?;
        Ok(Watcher {
            started,
            shared,
            handle: Some(handle),
        })
    }

    /// 終わりの時刻を控えてスレッドの終わりを待ち、数えてよい終わりの時刻を返す。スレッドが panic で先に終わって
    /// いれば、最後に答えを受け取った時刻まで (見ていない時間を、見張った長さや区間に入れない)
    fn stop(&mut self) -> u64 {
        // 時刻は錠の中で読む。スレッドが終わりを知らずに足した答えは、必ずこの時刻以前のものになる
        let end_ms = {
            let mut g = lock(&self.shared);
            let now = since_ms(self.started);
            *g.end_ms.get_or_insert(now)
        };
        match self.handle.take().map(JoinHandle::join) {
            Some(Err(_)) => lock(&self.shared).last_done_ms.min(end_ms),
            _ => end_ms,
        }
    }
}

impl ResponseWatch for Watcher {
    fn finish(mut self: Box<Self>) -> WatchOutcome {
        let end_ms = self.stop();
        let tracker = lock(&self.shared).tracker.take();
        tracker.map(|t| t.finish(end_ms)).unwrap_or_default()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watch_loop(started: Instant, shared: &Mutex<Shared>, mut probe: impl FnMut() -> Answer) {
    while lock(shared).end_ms.is_none() {
        let sent_ms = since_ms(started);
        let answer = probe();
        let done_ms = since_ms(started);
        {
            let mut guard = lock(shared);
            let g = &mut *guard;
            g.last_done_ms = done_ms;
            let Some(tracker) = g.tracker.as_mut() else {
                return;
            };
            match g.end_ms {
                Some(end_ms) => tracker.record_at_end(sent_ms, done_ms, answer, end_ms),
                None => tracker.record(sent_ms, done_ms, answer),
            }
            if g.end_ms.is_some() || tracker.is_lost() {
                return;
            }
        }
        // 上限まで待った後は、すぐ次を送る。すぐ返る相手には、時間切れや不明でも間隔を空ける
        if done_ms - sent_ms < PROBE_INTERVAL_MS {
            std::thread::sleep(Duration::from_millis(PROBE_INTERVAL_MS));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn gap(at_ms: u64, duration_ms: u64, recovered: bool) -> Gap {
        Gap {
            at_ms,
            duration_ms,
            recovered,
        }
    }

    #[test]
    fn tracker_chains_timeouts_into_one_gap() {
        let mut t = Tracker::new(60);
        t.record(0, 1, Answer::Responded);
        t.record(16, 116, Answer::TimedOut);
        t.record(116, 216, Answer::TimedOut);
        t.record(216, 300, Answer::Responded);
        let o = t.finish(400);
        assert_eq!(o.unresponsive, [gap(16, 284, true)]);
        assert_eq!((o.longest_ms, o.probes, o.watched_ms), (284, 4, 400));
        assert_eq!((o.omitted, o.lost_at_ms), (0, None));
    }

    #[test]
    fn tracker_counts_slow_answer_and_ignores_threshold_itself() {
        let mut t = Tracker::new(60);
        t.record(10, 70, Answer::Responded);
        let o = t.finish(100);
        assert_eq!((o.unresponsive.len(), o.longest_ms), (0, 60));

        let mut t = Tracker::new(60);
        t.record(10, 71, Answer::Responded);
        let o = t.finish(100);
        assert_eq!(o.unresponsive, [gap(10, 61, true)]);
        assert_eq!(o.longest_ms, 61);
    }

    #[test]
    fn tracker_unknown_neither_opens_nor_closes() {
        let mut t = Tracker::new(60);
        t.record(0, 100, Answer::TimedOut);
        t.record(100, 101, Answer::Unknown);
        t.record(116, 150, Answer::Responded);
        let o = t.finish(200);
        assert_eq!(o.unresponsive, [gap(0, 150, true)]);
        assert_eq!(o.probes, 2);

        let mut t = Tracker::new(60);
        t.record(0, 100, Answer::Unknown);
        t.record(100, 200, Answer::Unknown);
        let o = t.finish(200);
        assert_eq!(
            o,
            WatchOutcome {
                watched_ms: 200,
                ..WatchOutcome::default()
            }
        );
    }

    #[test]
    fn tracker_open_gap_at_end_is_not_recovered() {
        let mut t = Tracker::new(60);
        t.record(0, 1, Answer::Responded);
        t.record(16, 116, Answer::TimedOut);
        let o = t.finish(150);
        assert_eq!(o.unresponsive, [gap(16, 134, false)]);
        assert_eq!((o.longest_ms, o.watched_ms), (134, 150));
    }

    #[test]
    fn tracker_lost_window_closes_gap_and_stops() {
        let mut t = Tracker::new(60);
        t.record(0, 100, Answer::TimedOut);
        t.record(100, 130, Answer::Gone);
        assert!(t.is_lost());
        t.record(130, 900, Answer::Responded);
        t.record(900, 1000, Answer::TimedOut);
        t.record(1000, 1001, Answer::Gone);
        let o = t.finish(2000);
        assert_eq!(o.unresponsive, [gap(0, 130, false)]);
        assert_eq!((o.probes, o.longest_ms), (1, 130));
        assert_eq!((o.lost_at_ms, o.watched_ms), (Some(130), 130));
    }

    #[test]
    fn tracker_caps_gaps_and_keeps_longest() {
        let mut t = Tracker::new(60);
        let n = MAX_GAPS as u64;
        for i in 0..n {
            t.record(i * 100, i * 100 + 70, Answer::Responded);
        }
        t.record(n * 100, n * 100 + 500, Answer::Responded);
        let o = t.finish(n * 100 + 500);
        assert_eq!((o.unresponsive.len(), o.omitted), (MAX_GAPS, 1));
        assert_eq!(o.unresponsive[0], gap(0, 70, true));
        assert_eq!(o.longest_ms, 500);
    }

    #[test]
    fn answer_after_end_counts_as_unanswered() {
        for answer in [Answer::Responded, Answer::TimedOut] {
            let mut t = Tracker::new(5);
            t.record_at_end(90, 180, answer, 100);
            let o = t.finish(100);
            assert_eq!(o.unresponsive, [gap(90, 10, false)], "{answer:?}");
            assert_eq!((o.probes, o.longest_ms), (1, 10), "{answer:?}");
        }

        // 終わり以後に送ったものと、またいだ不明・消えたは捨てる
        let mut t = Tracker::new(5);
        t.record_at_end(100, 180, Answer::TimedOut, 100);
        t.record_at_end(90, 180, Answer::Unknown, 100);
        t.record_at_end(90, 180, Answer::Gone, 100);
        let o = t.finish(100);
        assert_eq!(
            o,
            WatchOutcome {
                watched_ms: 100,
                ..WatchOutcome::default()
            }
        );

        // 開いていた区間は、またいだ答えが何でも、始まりから終わりまで
        for answer in [
            Answer::Responded,
            Answer::TimedOut,
            Answer::Unknown,
            Answer::Gone,
        ] {
            let mut t = Tracker::new(5);
            t.record(0, 90, Answer::TimedOut);
            t.record_at_end(90, 180, answer, 100);
            let o = t.finish(100);
            assert_eq!(o.unresponsive, [gap(0, 100, false)], "{answer:?}");
            assert_eq!(o.lost_at_ms, None, "{answer:?}");
        }

        // 終わりまでに返った答えは、普段どおり
        let mut t = Tracker::new(5);
        t.record_at_end(80, 100, Answer::Responded, 100);
        assert_eq!(t.finish(100).unresponsive, [gap(80, 20, true)]);
    }

    #[test]
    fn outcome_json_omits_empty_fields() {
        let mut t = Tracker::new(60);
        t.record(18, 430, Answer::Responded);
        let o = t.finish(3020);
        assert_eq!(
            serde_json::to_value(&o).unwrap(),
            serde_json::json!({
                "watched_ms": 3020, "probes": 1, "longest_ms": 412,
                "unresponsive": [{ "at_ms": 18, "duration_ms": 412, "recovered": true }]
            })
        );
        let v = serde_json::to_value(WatchOutcome {
            omitted: 2,
            lost_at_ms: Some(7),
            ..o
        })
        .unwrap();
        assert_eq!(
            (&v["omitted"], &v["lost_at_ms"]),
            (&2.into(), &7.into()),
            "{v}"
        );
    }

    #[test]
    fn watcher_reports_scripted_gap() {
        let (tx, rx) = mpsc::channel();
        let mut calls = 0;
        // 3 回目からは不明を返し、PC の負荷で遅れても区間が増えないようにする
        let w = Watcher::spawn(60, move || {
            calls += 1;
            let _ = tx.send(calls);
            match calls {
                1 => {
                    std::thread::sleep(Duration::from_millis(200));
                    Answer::TimedOut
                }
                2 => Answer::Responded,
                _ => Answer::Unknown,
            }
        })
        .unwrap();
        // 3 回目が始まっていれば、2 回目までは記録されている
        while rx.recv_timeout(Duration::from_secs(10)).unwrap() < 3 {}
        let o = Box::new(w).finish();
        assert_eq!((o.unresponsive.len(), o.probes), (1, 2), "{o:?}");
        let g = &o.unresponsive[0];
        assert!(g.recovered && g.duration_ms >= 200, "{o:?}");
        assert_eq!(o.longest_ms, g.duration_ms);
        assert!(o.watched_ms >= g.at_ms + g.duration_ms, "{o:?}");
    }

    #[test]
    fn watcher_stops_thread_on_finish_and_drop() {
        for finish in [true, false] {
            let held = Arc::new(());
            let in_probe = Arc::clone(&held);
            let (tx, rx) = mpsc::channel();
            let w = Watcher::spawn(60, move || {
                let _keep = &in_probe;
                let _ = tx.send(());
                std::thread::sleep(Duration::from_millis(200));
                Answer::Responded
            })
            .unwrap();
            // 問い合わせの途中で終わらせる
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(Arc::strong_count(&held), 2);
            if finish {
                let o = Box::new(w).finish();
                // 終わりの後に返った応答を、終わりを越えて数えない。送った時刻と終わりが同じ ms なら捨てるので、
                // probes は 0 にも 1 にもなる
                assert!(o.longest_ms <= o.watched_ms, "{o:?}");
            } else {
                drop(w);
            }
            assert_eq!(Arc::strong_count(&held), 1, "finish={finish}");
        }
    }

    #[test]
    fn watcher_ends_by_itself_when_window_is_gone() {
        let (tx, rx) = mpsc::channel::<()>();
        let w = Watcher::spawn(60, move || {
            let _keep = &tx;
            Answer::Gone
        })
        .unwrap();
        // 閉包が捨てられて送り手が消えるのは、終わらせる前にスレッドが自分で終わったとき
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        let o = Box::new(w).finish();
        assert_eq!(o.lost_at_ms, Some(o.watched_ms));
        assert_eq!(o.probes, 0);
    }

    #[test]
    fn watcher_survives_probe_panic() {
        // 1 回目で panic: 空の結果
        let (tx, rx) = mpsc::channel::<()>();
        let w = Watcher::spawn(60, move || {
            let _keep = &tx;
            panic!("テストの panic")
        })
        .unwrap();
        // 送り手が消えるのは、panic でスレッドが閉包を捨てたとき
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert_eq!(Box::new(w).finish(), WatchOutcome::default());

        // 記録の後で panic: それまでの記録。見ていない時間は入れない
        let (tx, rx) = mpsc::channel::<()>();
        let mut calls = 0;
        let w = Watcher::spawn(10, move || {
            let _keep = &tx;
            calls += 1;
            assert!(calls < 2, "テストの panic");
            std::thread::sleep(Duration::from_millis(20));
            Answer::TimedOut
        })
        .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        let o = Box::new(w).finish();
        assert_eq!((o.probes, o.unresponsive.len()), (1, 1), "{o:?}");
        let g = &o.unresponsive[0];
        assert!(!g.recovered && g.duration_ms >= 20, "{o:?}");
        assert_eq!(o.watched_ms, g.at_ms + g.duration_ms);
    }
}
