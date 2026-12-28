//! サインアウトの知らせ (`end_session`。D-252) を送る順と、途中でやめるときの締めの決まり。OS と同じく、窓ごとに
//! 問い合わせ (`WM_QUERYENDSESSION`) を 1 つずつ送って返事を待ち、全部が同意したら「終わる」(`WM_ENDSESSION`) を
//! 1 つずつ伝えて処理が終わるのを待つ。返事に数秒かかりうるので裏のスレッドで送る。ここは Win32 に触れない部分で、
//! 送る口 (`SessionPort`) と時計を受け取る。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;

use crate::device::{Clock, SystemClock};

/// 返りを待って送った 1 通の結果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// 窓の手続きが返った。値はその返り値
    Returned(usize),
    /// 上限まで待っても返らなかった
    TimedOut,
    /// 窓が壊れたか、窓のスレッドが終わった (処理の間に終わったときも)
    Gone,
    /// ほかの失敗。値は `GetLastError`
    Failed(u32),
}

/// 窓へ知らせを送る口。裏のスレッドと、締める側のスレッドの両方から呼ばれる
pub trait SessionPort: Send + Sync {
    /// `WM_QUERYENDSESSION` を送り、返事を `limit_ms` まで待つ
    fn ask(&self, hwnd: usize, limit_ms: u64) -> SendOutcome;
    /// 「終わる」の `WM_ENDSESSION` を送り、処理が終わるのを `limit_ms` まで待つ
    fn tell_ending(&self, hwnd: usize, limit_ms: u64) -> SendOutcome;
    /// `WM_ENDSESSION` (`ending` が偽なら「終わらない」) を待たずに置く
    fn notify(&self, hwnd: usize, ending: bool);
}

/// 問い合わせへの返事
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Agreed,
    Refused,
    TimedOut,
    Gone,
    Failed,
}

/// `WM_ENDSESSION` を送った結果
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndResult {
    Returned,
    /// 処理の間に窓が壊れた (多くはプロセスが終わった)
    Gone,
    TimedOut,
    Failed,
    /// 待たずに置いた (「終わらない」はいつもこれ)
    Notified,
}

/// アプリに伝えた結論
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Told {
    Ending,
    Cancelled,
}

/// 窓 1 つの答え。None は、送っていないか、返りを待つのをやめた
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub reply: Option<Reply>,
    /// 問い合わせてから返るまで
    pub reply_ms: Option<u64>,
    pub end: Option<EndResult>,
    /// 「終わる」を送ってから返るまで
    pub end_ms: Option<u64>,
}

/// ある時点の進み具合
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionProgress {
    /// もう結果が変わらない
    pub done: bool,
    /// None は、まだ伝えていないか、伝える窓が無かった
    pub told: Option<Told>,
    /// 渡した窓の順
    pub answers: Vec<Answer>,
}

impl SessionProgress {
    /// `windows` 枚のどれにも、まだ送っていない
    pub fn new(windows: usize) -> Self {
        SessionProgress {
            done: false,
            told: None,
            answers: vec![Answer::default(); windows],
        }
    }

    /// 拒んだ窓があれば `Some(false)`。同意した窓があり、残りも同意したか壊れたなら `Some(true)`。ほかは分からない
    pub fn agreed(&self) -> Option<bool> {
        let has = |r: Reply| self.answers.iter().any(|a| a.reply == Some(r));
        if has(Reply::Refused) {
            return Some(false);
        }
        let rest_fine = self
            .answers
            .iter()
            .all(|a| matches!(a.reply, Some(Reply::Agreed | Reply::Gone)));
        (rest_fine && has(Reply::Agreed)).then_some(true)
    }
}

/// 送り始めた知らせ (`Desktop::begin_end_session`)。捨てるだけでも締まる
pub trait SessionEnding {
    fn poll(&self) -> SessionProgress;
    /// 締める: これ以上は待たず、伝え残しを置いて、最後の進み具合を返す。2 度目は何も送らない。
    /// 問い合わせの途中なら、問い合わせた窓に「終わらない」を伝える (放っておくと、終わる支度をしたまま戻らない
    /// アプリがありうる)。「終わる」を伝え始めた後なら、残りの窓にも「終わる」を伝える (一部の窓だけが終わると
    /// 思っている状態で残さない)
    fn settle(&mut self) -> SessionProgress;
}

#[derive(Debug)]
struct State {
    progress: SessionProgress,
    /// 今の段 (問い合わせか、伝えるか) で、`windows` の頭から何枚目まで手を付けたか。印は送る前に付ける
    sent: usize,
}

/// スレッドと締める側が分け合う状態。返りを待つ間は錠を持たない
#[derive(Debug)]
struct Shared {
    windows: Vec<usize>,
    /// 全部が同意しても「終わらない」と伝える
    cancel: bool,
    state: Mutex<State>,
}

impl Shared {
    fn new(windows: Vec<usize>, cancel: bool) -> Self {
        let progress = SessionProgress::new(windows.len());
        Shared {
            windows,
            cancel,
            state: Mutex::new(State { progress, sent: 0 }),
        }
    }

    /// 毒の入った Mutex も読み続ける (知らせの失敗で実行を落とさない)
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `i` 枚目に送る印を付け、(今の時刻, 残り時間) を返す。締めてあるか、残りが無ければ締めて `None`。
    /// 時計は 1 回だけ読む (残りを確かめた後に読み直すと、上限 0 で送りうる)
    fn start_sending(
        &self,
        i: usize,
        port: &dyn SessionPort,
        now: &dyn Fn() -> u64,
        timeout_ms: u64,
    ) -> Option<(u64, u64)> {
        let mut s = self.lock();
        if s.progress.done {
            return None;
        }
        let at = now();
        let left = timeout_ms.saturating_sub(at);
        if left == 0 {
            self.close(&mut s, port);
            return None;
        }
        s.sent = i + 1;
        Some((at, left))
    }

    /// 締めの本体 (`SessionEnding::settle`)。錠の中で伝えるので、`done` を見た側は、伝え終わったと分かる
    fn close(&self, s: &mut State, port: &dyn SessionPort) {
        let p = &mut s.progress;
        if p.done {
            return;
        }
        let ending = p.told == Some(Told::Ending);
        let rest = if ending {
            s.sent..self.windows.len()
        } else {
            0..s.sent
        };
        for i in rest {
            if p.answers[i].reply == Some(Reply::Gone) {
                continue;
            }
            port.notify(self.windows[i], ending);
            p.answers[i].end = Some(EndResult::Notified);
            p.told.get_or_insert(Told::Cancelled);
        }
        p.done = true;
    }
}

/// 裏のスレッドの本体。`now` は始めてからのミリ秒で、問い合わせと知らせの合計を `timeout_ms` までにする
fn run_session(shared: &Shared, port: &dyn SessionPort, now: &dyn Fn() -> u64, timeout_ms: u64) {
    for (i, &hwnd) in shared.windows.iter().enumerate() {
        let Some((at, left)) = shared.start_sending(i, port, now, timeout_ms) else {
            return;
        };
        let outcome = port.ask(hwnd, left);
        let took = now().saturating_sub(at);
        let mut s = shared.lock();
        if s.progress.done {
            // 印を付けてから送るまでの間に締められると、「終わらない」が問い合わせより先に届き、アプリは終わる
            // 支度のまま残る。重ねて届いても害は無いので、もう 1 度送る
            if outcome != SendOutcome::Gone {
                port.notify(hwnd, false);
            }
            return;
        }
        let reply = match outcome {
            SendOutcome::Returned(0) => Reply::Refused,
            SendOutcome::Returned(_) => Reply::Agreed,
            SendOutcome::TimedOut => Reply::TimedOut,
            SendOutcome::Gone => Reply::Gone,
            SendOutcome::Failed(_) => Reply::Failed,
        };
        let answer = &mut s.progress.answers[i];
        answer.reply = Some(reply);
        answer.reply_ms = Some(took);
        if !matches!(reply, Reply::Agreed | Reply::Gone) {
            shared.close(&mut s, port);
            return;
        }
    }

    let targets: Vec<usize> = {
        let mut s = shared.lock();
        if s.progress.done {
            return;
        }
        if shared.cancel || now() >= timeout_ms {
            shared.close(&mut s, port);
            return;
        }
        let alive = |i: &usize| s.progress.answers[*i].reply != Some(Reply::Gone);
        let targets: Vec<usize> = (0..shared.windows.len()).filter(alive).collect();
        if targets.is_empty() {
            s.progress.done = true;
            return;
        }
        s.progress.told = Some(Told::Ending);
        s.sent = 0;
        targets
    };

    for i in targets {
        let Some((at, left)) = shared.start_sending(i, port, now, timeout_ms) else {
            return;
        };
        let outcome = port.tell_ending(shared.windows[i], left);
        let took = now().saturating_sub(at);
        let mut s = shared.lock();
        if s.progress.done {
            return;
        }
        let end = match outcome {
            SendOutcome::Returned(_) => EndResult::Returned,
            SendOutcome::TimedOut => EndResult::TimedOut,
            SendOutcome::Gone => EndResult::Gone,
            SendOutcome::Failed(_) => EndResult::Failed,
        };
        let answer = &mut s.progress.answers[i];
        answer.end = Some(end);
        answer.end_ms = Some(took);
        if end == EndResult::TimedOut {
            shared.close(&mut s, port);
            return;
        }
    }
    shared.lock().progress.done = true;
}

/// 裏のスレッドで送っている知らせ
pub struct EndSessionRun {
    shared: Arc<Shared>,
    port: Arc<dyn SessionPort>,
}

impl EndSessionRun {
    /// 送り始める。`timeout_ms` は、この呼び出しの頭から数える。`cancel` なら、全部が同意しても「終わらない」と伝える
    pub fn spawn(
        port: Arc<dyn SessionPort>,
        windows: Vec<usize>,
        cancel: bool,
        timeout_ms: u64,
    ) -> std::io::Result<EndSessionRun> {
        let clock = SystemClock::new();
        let shared = Arc::new(Shared::new(windows, cancel));
        let (thread_shared, thread_port) = (Arc::clone(&shared), Arc::clone(&port));
        std::thread::Builder::new()
            .name("ai-cu-end-session".into())
            .spawn(move || {
                run_session(
                    &thread_shared,
                    thread_port.as_ref(),
                    &|| clock.now_ms(),
                    timeout_ms,
                );
            })?;
        Ok(EndSessionRun { shared, port })
    }
}

impl SessionEnding for EndSessionRun {
    fn poll(&self) -> SessionProgress {
        self.shared.lock().progress.clone()
    }

    fn settle(&mut self) -> SessionProgress {
        let mut s = self.shared.lock();
        self.shared.close(&mut s, self.port.as_ref());
        s.progress.clone()
    }
}

/// 締めるだけで、スレッドの終わりは待たない (相手の返事を待っている間は、最長 `timeout_ms` 戻らない)
impl Drop for EndSessionRun {
    fn drop(&mut self) {
        self.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use Call::{Ask, End, Notify};
    use SendOutcome::{Failed, Gone, Returned, TimedOut};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Call {
        Ask(usize),
        End(usize),
        Notify(usize, bool),
    }

    /// 締める時点
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum When {
        /// 印は付いたが、まだ送っていない
        BeforeSend,
        /// 送って、返りを待っている
        AfterSend,
    }

    /// 台本どおりに答え、呼ばれた順と上限を記録し、模擬の時計を進める口。台本に無ければ、問い合わせは 10 ms で同意し、
    /// 「終わる」は 20 ms で返る
    struct FakePort {
        shared: Shared,
        script: Vec<(Call, SendOutcome, u64)>,
        settle_at: Option<(Call, When)>,
        clock: AtomicU64,
        calls: Mutex<Vec<Call>>,
        limits: Mutex<Vec<u64>>,
        /// 送る途中の締めが返った時点の、記録と進み具合
        settled: Mutex<Option<(Vec<Call>, SessionProgress)>>,
    }

    impl FakePort {
        fn new(windows: &[usize], script: &[(Call, SendOutcome, u64)]) -> Self {
            FakePort {
                shared: Shared::new(windows.to_vec(), false),
                script: script.to_vec(),
                settle_at: None,
                clock: AtomicU64::new(0),
                calls: Mutex::new(Vec::new()),
                limits: Mutex::new(Vec::new()),
                settled: Mutex::new(None),
            }
        }

        fn cancelling(mut self) -> Self {
            self.shared.cancel = true;
            self
        }

        fn settling_at(mut self, call: Call, when: When) -> Self {
            self.settle_at = Some((call, when));
            self
        }

        fn settle(&self) -> SessionProgress {
            let mut s = self.shared.lock();
            self.shared.close(&mut s, self);
            s.progress.clone()
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        fn run(&self, timeout_ms: u64) -> SessionProgress {
            let now = || self.clock.load(Ordering::Relaxed);
            run_session(&self.shared, self, &now, timeout_ms);
            self.shared.lock().progress.clone()
        }

        fn send(&self, call: Call, limit_ms: u64, default: (SendOutcome, u64)) -> SendOutcome {
            assert!(limit_ms > 0, "上限 0 で送らない: {call:?}");
            let settle_if = |when| {
                if self.settle_at == Some((call, when)) {
                    let progress = self.settle();
                    *self.settled.lock().unwrap() = Some((self.calls(), progress));
                }
            };
            settle_if(When::BeforeSend);
            self.calls.lock().unwrap().push(call);
            self.limits.lock().unwrap().push(limit_ms);
            settle_if(When::AfterSend);
            let scripted = self.script.iter().find(|(c, _, _)| *c == call);
            let (outcome, took) = scripted.map_or(default, |(_, o, ms)| (*o, *ms));
            self.clock.fetch_add(took, Ordering::Relaxed);
            outcome
        }
    }

    impl SessionPort for FakePort {
        fn ask(&self, hwnd: usize, limit_ms: u64) -> SendOutcome {
            self.send(Ask(hwnd), limit_ms, (Returned(1), 10))
        }

        fn tell_ending(&self, hwnd: usize, limit_ms: u64) -> SendOutcome {
            self.send(End(hwnd), limit_ms, (Returned(0), 20))
        }

        fn notify(&self, hwnd: usize, ending: bool) {
            self.calls.lock().unwrap().push(Notify(hwnd, ending));
        }
    }

    fn answer(reply: Option<(Reply, u64)>, end: Option<EndResult>, end_ms: Option<u64>) -> Answer {
        Answer {
            reply: reply.map(|(r, _)| r),
            reply_ms: reply.map(|(_, ms)| ms),
            end,
            end_ms,
        }
    }

    #[test]
    fn asks_every_window_then_tells_ending_in_order() {
        let port = FakePort::new(&[1, 2, 3], &[(Ask(2), Returned(7), 300)]);
        let p = port.run(1000);
        assert_eq!(
            port.calls(),
            [Ask(1), Ask(2), Ask(3), End(1), End(2), End(3)]
        );
        assert_eq!(p.agreed(), Some(true));
        assert_eq!((p.done, p.told), (true, Some(Told::Ending)));
        let one = |ms| {
            answer(
                Some((Reply::Agreed, ms)),
                Some(EndResult::Returned),
                Some(20),
            )
        };
        assert_eq!(p.answers, [one(10), one(300), one(10)]);
        // 上限は、送るときの残り時間
        assert_eq!(
            *port.limits.lock().unwrap(),
            [1000, 990, 690, 680, 660, 640]
        );
    }

    #[test]
    fn refusal_stops_asking_and_cancels_asked_only() {
        let port = FakePort::new(&[1, 2, 3], &[(Ask(2), Returned(0), 10)]);
        let p = port.run(1000);
        assert_eq!(
            port.calls(),
            [Ask(1), Ask(2), Notify(1, false), Notify(2, false)]
        );
        assert_eq!(p.agreed(), Some(false));
        assert_eq!((p.done, p.told), (true, Some(Told::Cancelled)));
        assert_eq!(
            p.answers,
            [
                answer(Some((Reply::Agreed, 10)), Some(EndResult::Notified), None),
                answer(Some((Reply::Refused, 10)), Some(EndResult::Notified), None),
                Answer::default(),
            ]
        );
    }

    #[test]
    fn timed_out_or_failed_query_cancels() {
        for (outcome, reply) in [(TimedOut, Reply::TimedOut), (Failed(5), Reply::Failed)] {
            let port = FakePort::new(&[1, 2, 3], &[(Ask(2), outcome, 10)]);
            let p = port.run(1000);
            assert_eq!(
                port.calls(),
                [Ask(1), Ask(2), Notify(1, false), Notify(2, false)],
                "{outcome:?}"
            );
            assert_eq!(p.answers[1].reply, Some(reply));
            assert_eq!(p.agreed(), None, "{outcome:?}");
            assert_eq!((p.done, p.told), (true, Some(Told::Cancelled)));
        }
    }

    #[test]
    fn gone_window_is_skipped() {
        let port = FakePort::new(&[1, 2, 3], &[(Ask(2), Gone, 10)]);
        let p = port.run(1000);
        assert_eq!(port.calls(), [Ask(1), Ask(2), Ask(3), End(1), End(3)]);
        assert_eq!(p.agreed(), Some(true));
        assert_eq!(p.answers[1], answer(Some((Reply::Gone, 10)), None, None));

        let port = FakePort::new(&[1, 2], &[(Ask(1), Gone, 10), (Ask(2), Gone, 10)]);
        let p = port.run(1000);
        assert_eq!(port.calls(), [Ask(1), Ask(2)]);
        assert_eq!((p.done, p.told, p.agreed()), (true, None, None));
    }

    #[test]
    fn cancel_asks_all_then_notifies_false() {
        let port = FakePort::new(&[1, 2], &[]).cancelling();
        let p = port.run(1000);
        assert_eq!(
            port.calls(),
            [Ask(1), Ask(2), Notify(1, false), Notify(2, false)]
        );
        assert_eq!(p.agreed(), Some(true));
        assert_eq!((p.done, p.told), (true, Some(Told::Cancelled)));
    }

    #[test]
    fn no_time_left_after_asking_cancels() {
        let port = FakePort::new(&[1, 2], &[(Ask(2), Returned(1), 200)]);
        let p = port.run(100);
        assert_eq!(
            port.calls(),
            [Ask(1), Ask(2), Notify(1, false), Notify(2, false)]
        );
        assert_eq!(p.agreed(), Some(true));
        assert_eq!((p.done, p.told), (true, Some(Told::Cancelled)));
    }

    #[test]
    fn no_time_left_between_windows_stops_asking() {
        let port = FakePort::new(&[1, 2, 3], &[(Ask(2), Returned(1), 90)]);
        let p = port.run(100);
        assert_eq!(
            port.calls(),
            [Ask(1), Ask(2), Notify(1, false), Notify(2, false)]
        );
        assert_eq!(p.agreed(), None);
        assert_eq!((p.done, p.told), (true, Some(Told::Cancelled)));
        assert_eq!(p.answers[2], Answer::default());
    }

    /// (a) 1 枚目の処理が時間切れなら、時計に残りがあっても待つのをやめる。(b) 1 枚目が返ったときに時間が尽きた。
    /// どちらも残りの窓に「終わる」を置き、1 枚目には送り直さない
    #[test]
    fn told_ending_reaches_every_window_even_when_time_runs_out() {
        for (outcome, took, end) in [
            (TimedOut, 20, EndResult::TimedOut),
            (Returned(0), 70, EndResult::Returned),
        ] {
            let port = FakePort::new(&[1, 2, 3], &[(End(1), outcome, took)]);
            let p = port.run(100);
            assert_eq!(
                port.calls(),
                [
                    Ask(1),
                    Ask(2),
                    Ask(3),
                    End(1),
                    Notify(2, true),
                    Notify(3, true)
                ],
                "{outcome:?}"
            );
            assert_eq!((p.done, p.told), (true, Some(Told::Ending)));
            let ends: Vec<_> = p.answers.iter().map(|a| (a.end, a.end_ms)).collect();
            assert_eq!(
                ends,
                [
                    (Some(end), Some(took)),
                    (Some(EndResult::Notified), None),
                    (Some(EndResult::Notified), None),
                ],
                "{outcome:?}"
            );
        }
    }

    /// 「終わる」の処理の中で窓が壊れても、送れなくても、待つのはやめずに次の窓へ進む
    #[test]
    fn ending_continues_after_gone_or_failed() {
        let port = FakePort::new(&[1, 2, 3], &[(End(1), Gone, 30), (End(2), Failed(5), 10)]);
        let p = port.run(1000);
        assert_eq!(
            port.calls(),
            [Ask(1), Ask(2), Ask(3), End(1), End(2), End(3)]
        );
        assert_eq!((p.done, p.told), (true, Some(Told::Ending)));
        let ends: Vec<_> = p.answers.iter().map(|a| (a.end, a.end_ms)).collect();
        assert_eq!(
            ends,
            [
                (Some(EndResult::Gone), Some(30)),
                (Some(EndResult::Failed), Some(10)),
                (Some(EndResult::Returned), Some(20)),
            ]
        );
    }

    /// 締めるときも、壊れたと分かっている窓には置かず、伝えたことにもしない
    #[test]
    fn closing_skips_gone_window() {
        let port = FakePort::new(&[1, 2, 3], &[(Ask(1), Gone, 10), (Ask(2), Returned(0), 10)]);
        let p = port.run(1000);
        assert_eq!(port.calls(), [Ask(1), Ask(2), Notify(2, false)]);
        assert_eq!(p.answers[0], answer(Some((Reply::Gone, 10)), None, None));

        let port = FakePort::new(&[1, 2], &[(Ask(1), Gone, 10), (Ask(2), Gone, 10)]).cancelling();
        let p = port.run(1000);
        assert_eq!(port.calls(), [Ask(1), Ask(2)]);
        assert_eq!((p.done, p.told), (true, None), "伝える窓が無い");

        let port = FakePort::new(&[1, 2, 3], &[(Ask(2), Gone, 10), (End(1), TimedOut, 20)]);
        let p = port.run(1000);
        assert_eq!(
            port.calls(),
            [Ask(1), Ask(2), Ask(3), End(1), Notify(3, true)]
        );
        assert_eq!(p.answers[1], answer(Some((Reply::Gone, 10)), None, None));
    }

    /// スレッドが動き出す前に締めた
    #[test]
    fn settle_before_start_sends_nothing() {
        let port = FakePort::new(&[1, 2], &[]);
        let settled = port.settle();
        assert_eq!((settled.done, settled.told), (true, None));
        assert_eq!(port.run(1000), settled);
        assert_eq!(port.calls(), Vec::new());
    }

    /// 1 枚目の返りを書いてから、2 枚目に印を付けるまでの間に締めた。どちらの段でも、2 枚目には送り始めない
    #[test]
    fn settle_between_windows_stops_sending() {
        for (told, sent) in [
            (None, Notify(1, false)),
            (Some(Told::Ending), Notify(2, true)),
        ] {
            let port = FakePort::new(&[1, 2], &[]);
            {
                let mut s = port.shared.lock();
                s.progress.told = told;
                s.sent = 1;
            }
            port.settle();
            let next = port.shared.start_sending(1, &port, &|| 0, 1000);
            assert_eq!(next, None, "{told:?}");
            assert_eq!(port.calls(), [sent], "{told:?}");
        }
    }

    #[test]
    fn settle_while_asking_cancels_every_asked_window() {
        let port = FakePort::new(&[1, 2, 3], &[]).settling_at(Ask(2), When::AfterSend);
        let after = port.run(1000);
        let sent = [Ask(1), Ask(2), Notify(1, false), Notify(2, false)];
        let (calls, p) = port.settled.lock().unwrap().clone().unwrap();
        assert_eq!(calls, sent, "返事を待っている窓にも、待たずに伝える");
        assert_eq!((p.done, p.told), (true, Some(Told::Cancelled)));
        assert_eq!(p.answers[1], answer(None, Some(EndResult::Notified), None));
        assert_eq!(p.agreed(), None);

        // 返事が返った後は、送り直しが 1 回だけ。締めた後の返事は結果に書かない
        assert_eq!(port.calls()[..4], sent);
        assert_eq!(port.calls()[4..], [Notify(2, false)]);
        assert_eq!(after, p);
    }

    #[test]
    fn cancel_follows_a_query_sent_after_settle() {
        let port = FakePort::new(&[1, 2, 3], &[]).settling_at(Ask(2), When::BeforeSend);
        port.run(1000);
        assert_eq!(
            port.calls(),
            [
                Ask(1),
                Notify(1, false),
                Notify(2, false),
                Ask(2),
                Notify(2, false)
            ]
        );

        let port =
            FakePort::new(&[1, 2, 3], &[(Ask(2), Gone, 10)]).settling_at(Ask(2), When::BeforeSend);
        port.run(1000);
        assert_eq!(
            port.calls(),
            [Ask(1), Notify(1, false), Notify(2, false), Ask(2)],
            "壊れた窓には送り直さない"
        );
    }

    #[test]
    fn settle_while_telling_notifies_the_rest() {
        let port = FakePort::new(&[1, 2, 3], &[]).settling_at(End(1), When::AfterSend);
        let after = port.run(1000);
        assert_eq!(
            port.calls(),
            [
                Ask(1),
                Ask(2),
                Ask(3),
                End(1),
                Notify(2, true),
                Notify(3, true)
            ]
        );
        let (_, p) = port.settled.lock().unwrap().clone().unwrap();
        assert_eq!((p.done, p.told), (true, Some(Told::Ending)));
        let ends: Vec<_> = p.answers.iter().map(|a| a.end).collect();
        let notified = Some(EndResult::Notified);
        assert_eq!(ends, [None, notified, notified]);
        assert_eq!(after, p);
    }

    #[test]
    fn settle_after_done_sends_nothing() {
        let ended = FakePort::new(&[1, 2], &[]);
        let refused = FakePort::new(&[1, 2], &[(Ask(1), Returned(0), 10)]);
        let settled = FakePort::new(&[1, 2], &[]).settling_at(Ask(1), When::AfterSend);
        for port in [ended, refused, settled] {
            let p = port.run(1000);
            let calls = port.calls();
            assert_eq!(port.settle(), p);
            assert_eq!(port.settle(), p);
            assert_eq!(port.calls(), calls);
        }
    }

    /// 放すまで返事をしない口。待つ上限は、`Drop` がスレッドを待つ形に壊れても、テストが止まらないため
    struct BlockingPort {
        asked: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
        notified: mpsc::Sender<(usize, bool)>,
    }

    impl SessionPort for BlockingPort {
        fn ask(&self, _hwnd: usize, _limit_ms: u64) -> SendOutcome {
            let _ = self.asked.send(());
            let release = self.release.lock().unwrap();
            let _ = release.recv_timeout(Duration::from_secs(5));
            Returned(1)
        }

        fn tell_ending(&self, hwnd: usize, _limit_ms: u64) -> SendOutcome {
            panic!("締めた後に「終わる」を伝えない: {hwnd}")
        }

        fn notify(&self, hwnd: usize, ending: bool) {
            let _ = self.notified.send((hwnd, ending));
        }
    }

    #[test]
    fn drop_settles_without_waiting_for_reply() {
        let long = Duration::from_secs(10);
        let (asked_tx, asked) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let (notified_tx, notified) = mpsc::channel();
        let port = Arc::new(BlockingPort {
            asked: asked_tx,
            release: Mutex::new(release_rx),
            notified: notified_tx,
        });
        let run = EndSessionRun::spawn(port, vec![1, 2], false, 60_000).unwrap();
        asked.recv_timeout(long).unwrap();
        assert_eq!(run.poll(), SessionProgress::new(2), "返事を待つ間");

        let started = Instant::now();
        drop(run);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(notified.try_recv(), Ok((1, false)));

        release.send(()).unwrap();
        assert_eq!(notified.recv_timeout(long), Ok((1, false)), "送り直し");
        // 口の持ち主がいなくなるのは、スレッドが終わったとき
        assert_eq!(
            notified.recv_timeout(long),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
