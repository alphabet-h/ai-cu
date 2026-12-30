//! `until` つきの scroll の判定 (純関数。D-255): 要素が見えたか、次のノッチへ進むか、読み続けるか、止まるか。
//!
//! 送る・待つ・読むのは実行器 (src/run.rs) で、ここは読みの列と時間だけから次の手を決める。

use crate::elements::UiElement;
use crate::error::reason;
use crate::geometry::Rect;
use crate::plan::{
    SCROLL_MOVE_WAIT_MS, SCROLL_SETTLE_MAX_MS, SCROLL_STILL_NOTCHES, SCROLL_UNSEEN_WAIT_MS,
};

/// 要素の、大きさのある矩形 (無いか大きさ 0 なら None)
fn sized_rect(e: &UiElement) -> Option<Rect> {
    e.rect.filter(|r| r.w > 0 && r.h > 0)
}

/// 要素が見えているか: 大きさのある矩形を持ち、`clipped` でも `offscreen` でもない。「見えた」の定義はここだけに置く
fn is_visible(e: &UiElement) -> bool {
    sized_rect(e).is_some() && !e.clipped && !e.offscreen
}

/// 合う要素の、大きさのある矩形の列 (木の順。`offscreen` の矩形も含む)。動いたかはこの列の違いで見る
fn placed_rects(elements: &[UiElement]) -> Vec<Rect> {
    elements.iter().filter_map(sized_rect).collect()
}

/// 見えないまま止まった理由 (15 の `error.reason` と `error.detail.stopped_by`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollStop {
    /// `clicks` の数だけ回した
    LimitReached,
    /// 続けて `SCROLL_STILL_NOTCHES` ノッチ、要素の矩形が動かなかった
    NotMoving,
    /// `timeout_ms` を過ぎた
    Timeout,
}

impl ScrollStop {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            ScrollStop::LimitReached => reason::LIMIT_REACHED,
            ScrollStop::NotMoving => reason::NOT_MOVING,
            ScrollStop::Timeout => reason::TIMEOUT,
        }
    }

    /// 失敗の message に書く理由
    pub(crate) fn describe(self) -> String {
        match self {
            ScrollStop::LimitReached => "上限のノッチ数まで回した".into(),
            ScrollStop::NotMoving => {
                format!("続けて {SCROLL_STILL_NOTCHES} ノッチ、回しても要素が動かなかった")
            }
            ScrollStop::Timeout => "timeout_ms を過ぎた".into(),
        }
    }
}

/// 1 回の読みの後の次の手
#[derive(Debug, PartialEq)]
pub(crate) enum Next<'a> {
    /// 動きが落ち着いていないので、間を置いて読み直す
    ReadAgain,
    /// 見えた (合う要素のうち最初の見えているもの)
    Visible(&'a UiElement),
    /// 次のノッチを送る
    Notch,
    Stop(ScrollStop),
}

/// `until` つきの scroll の 1 つの操作の間の、判定の状態
#[derive(Debug)]
pub(crate) struct ScrollWatch {
    timeout_ms: u64,
    /// まだ送っていないノッチの数
    left: u32,
    /// 続けて動かなかったノッチの数
    still: u32,
    /// 前の見る (ノッチを送る前) の最後の矩形の列
    last: Vec<Rect>,
    /// 同じ見るの中の直前の読みの矩形の列。見るの始めは `last` と同じ
    prev: Vec<Rect>,
}

impl ScrollWatch {
    pub(crate) fn new(timeout_ms: u64, notches: u32) -> Self {
        ScrollWatch {
            timeout_ms,
            left: notches,
            still: 0,
            last: Vec::new(),
            prev: Vec::new(),
        }
    }

    /// 最初の見る (まだ何も送っていない)。`elapsed_ms` は見るを始めてから読み終えるまで
    pub(crate) fn first<'a>(&mut self, elements: &'a [UiElement], elapsed_ms: u64) -> Next<'a> {
        self.last = placed_rects(elements);
        self.decide(elements, elapsed_ms >= self.timeout_ms)
    }

    /// ノッチを 1 つ送った後の見るを始める
    pub(crate) fn notch_sent(&mut self) {
        self.left = self.left.saturating_sub(1);
        self.prev.clone_from(&self.last);
    }

    /// ノッチの後の見るの 1 回の読み。`waited_ms` はこの見るを始めてから読みを**始める**まで (遅い読みで、ノッチの直後の
    /// 古い 1 回だけから決めないため)、`elapsed_ms` は最初の見るを始めてから読み**終える**まで
    pub(crate) fn after_notch<'a>(
        &mut self,
        elements: &'a [UiElement],
        waited_ms: u64,
        elapsed_ms: u64,
    ) -> Next<'a> {
        let rects = placed_rects(elements);
        let timed_out = elapsed_ms >= self.timeout_ms;
        let moved = rects != self.last;
        let settled = if moved {
            rects == self.prev || waited_ms >= SCROLL_SETTLE_MAX_MS
        } else if rects.is_empty() {
            // 前の見るでも今も矩形が無いので、動いたかが分からない
            waited_ms >= SCROLL_UNSEEN_WAIT_MS
        } else {
            waited_ms >= SCROLL_MOVE_WAIT_MS
        };
        if !timed_out && !settled {
            self.prev = rects;
            return Next::ReadAgain;
        }
        if moved {
            self.still = 0;
        } else if elements
            .iter()
            .any(|e| !e.offscreen && sized_rect(e).is_some())
        {
            // offscreen の矩形は仮の値で動かないことがあるので、それしか無い間は数えない
            self.still += 1;
        }
        self.last = rects;
        self.decide(elements, timed_out)
    }

    /// 落ち着いた読みからの次の手。優先順は、見えた、時間切れ、動かない、上限
    fn decide<'a>(&self, elements: &'a [UiElement], timed_out: bool) -> Next<'a> {
        if let Some(e) = elements.iter().find(|e| is_visible(e)) {
            Next::Visible(e)
        } else if timed_out {
            Next::Stop(ScrollStop::Timeout)
        } else if self.still >= SCROLL_STILL_NOTCHES {
            Next::Stop(ScrollStop::NotMoving)
        } else if self.left == 0 {
            Next::Stop(ScrollStop::LimitReached)
        } else {
            Next::Notch
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 見えている要素。`y` は矩形の上端
    fn shown(y: i32) -> UiElement {
        UiElement {
            name: "保存".into(),
            control_type: "button".into(),
            automation_id: String::new(),
            class: String::new(),
            rect: Some(Rect::new(10, y, 40, 20)),
            enabled: true,
            offscreen: false,
            clipped: false,
            focused: false,
            password: false,
            toggle: None,
            selected: None,
            expanded: None,
            text: None,
        }
    }

    fn clipped(y: i32) -> UiElement {
        UiElement {
            clipped: true,
            ..shown(y)
        }
    }

    fn offscreen(y: i32) -> UiElement {
        UiElement {
            offscreen: true,
            ..shown(y)
        }
    }

    fn sized(rect: Option<Rect>) -> UiElement {
        UiElement { rect, ..shown(0) }
    }

    /// `first` を `elements` で済ませ、ノッチを 1 つ送った後の状態 (期限 10000 ms)
    fn after_first(elements: &[UiElement], notches: u32) -> ScrollWatch {
        let mut w = ScrollWatch::new(10_000, notches);
        assert_eq!(w.first(elements, 0), Next::Notch);
        w.notch_sent();
        w
    }

    #[test]
    fn visible_needs_sized_rect_and_no_marks() {
        for (e, want) in [
            (shown(0), true),
            (clipped(0), false),
            (offscreen(0), false),
            (sized(None), false),
            (sized(Some(Rect::new(1, 1, 0, 20))), false),
            (sized(Some(Rect::new(1, 1, 20, 0))), false),
        ] {
            assert_eq!(is_visible(&e), want, "{e:?}");
        }
    }

    /// 最初の見る: 見えていれば時間切れより先に成功、見えていなければ期限で時間切れか次のノッチ
    #[test]
    fn first_look_table() {
        let second = [clipped(200), shown(20)];
        for (elements, timeout, elapsed, want) in [
            (&second[..], 0, 0, Next::Visible(&second[1])),
            (&second[..1], 0, 0, Next::Stop(ScrollStop::Timeout)),
            (&second[..1], 500, 499, Next::Notch),
            (&second[..1], 500, 500, Next::Stop(ScrollStop::Timeout)),
            (&[], 500, 0, Next::Notch),
        ] {
            let mut w = ScrollWatch::new(timeout, 3);
            assert_eq!(w.first(elements, elapsed), want, "{timeout} {elapsed}");
        }
    }

    /// 動いたら、続けて 2 回同じになるまで読み続ける。落ち着かなくても上限で決める
    #[test]
    fn moving_rects_are_read_until_two_equal_reads_or_cap() {
        let mut w = after_first(&[clipped(200)], 5);
        assert_eq!(w.after_notch(&[clipped(190)], 50, 50), Next::ReadAgain);
        // 途中で見えても、落ち着くまで決めない (矩形は途中の値)
        assert_eq!(w.after_notch(&[shown(180)], 100, 100), Next::ReadAgain);
        assert_eq!(w.after_notch(&[shown(170)], 150, 150), Next::ReadAgain);
        let done = [shown(170)];
        assert_eq!(w.after_notch(&done, 200, 200), Next::Visible(&done[0]));

        let mut w = after_first(&[clipped(200)], 5);
        assert_eq!(w.after_notch(&[clipped(190)], 950, 950), Next::ReadAgain);
        assert_eq!(w.after_notch(&[clipped(180)], 1000, 1000), Next::Notch);
        assert_eq!(w.still, 0);
    }

    /// 動かないとする長さは、矩形があれば 500 ms、どちらの読みにも無ければ 150 ms
    #[test]
    fn unmoved_wait_depends_on_whether_rects_exist() {
        let mut w = after_first(&[clipped(200)], 5);
        assert_eq!(w.after_notch(&[clipped(200)], 499, 499), Next::ReadAgain);
        assert_eq!(w.after_notch(&[clipped(200)], 500, 500), Next::Notch);
        assert_eq!(w.still, 1);

        let mut w = after_first(&[], 5);
        assert_eq!(w.after_notch(&[], 149, 149), Next::ReadAgain);
        assert_eq!(w.after_notch(&[], 150, 150), Next::Notch);
        assert_eq!(w.still, 0, "矩形が無い間は数えない");
    }

    /// 現れた、消えたも「動いた」に数える
    #[test]
    fn appearing_and_disappearing_count_as_moved() {
        for (before, after) in [(vec![], vec![clipped(200)]), (vec![clipped(200)], vec![])] {
            let mut w = after_first(&before, 5);
            w.still = 2;
            assert_eq!(w.after_notch(&after, 600, 600), Next::ReadAgain);
            assert_eq!(w.after_notch(&after, 650, 650), Next::Notch);
            assert_eq!(w.still, 0);
        }
    }

    /// 続けて 3 ノッチ動かなければ止まる。途中で動けば数え直す。offscreen だけの間は数えも戻しもしない
    #[test]
    fn not_moving_after_three_still_notches() {
        let still = [clipped(200)];
        let mut w = after_first(&still, 9);
        assert_eq!(w.after_notch(&still, 500, 500), Next::Notch);
        w.notch_sent();
        assert_eq!(w.after_notch(&still, 500, 1000), Next::Notch);
        w.notch_sent();
        assert_eq!(
            w.after_notch(&still, 500, 1500),
            Next::Stop(ScrollStop::NotMoving)
        );

        let mut w = after_first(&still, 9);
        w.still = 2;
        assert_eq!(w.after_notch(&[clipped(190)], 50, 50), Next::ReadAgain);
        assert_eq!(w.after_notch(&[clipped(190)], 100, 100), Next::Notch);
        assert_eq!(w.still, 0);

        let far = [offscreen(200)];
        let mut w = after_first(&far, 9);
        w.still = 2;
        assert_eq!(w.after_notch(&far, 500, 500), Next::Notch);
        assert_eq!(w.still, 2);
    }

    /// 優先順: 見えた、時間切れ、動かない、上限
    #[test]
    fn decision_priority() {
        let still = [clipped(200)];
        let seen = [shown(200)];
        let make = |left| {
            let mut w = after_first(&still, left);
            w.still = 2;
            w
        };
        // 期限を過ぎた読みは、落ち着きを待たずに決める
        assert_eq!(
            make(1).after_notch(&seen, 50, 10_000),
            Next::Visible(&seen[0])
        );
        assert_eq!(
            make(1).after_notch(&still, 500, 10_000),
            Next::Stop(ScrollStop::Timeout)
        );
        assert_eq!(
            make(1).after_notch(&still, 500, 500),
            Next::Stop(ScrollStop::NotMoving)
        );
        assert_eq!(
            after_first(&still, 1).after_notch(&still, 500, 500),
            Next::Stop(ScrollStop::LimitReached)
        );
    }

    #[test]
    fn stop_reasons_are_stable() {
        for (stop, want) in [
            (ScrollStop::LimitReached, "limit_reached"),
            (ScrollStop::NotMoving, "not_moving"),
            (ScrollStop::Timeout, "timeout"),
        ] {
            assert_eq!(stop.reason(), want);
            assert!(!stop.describe().is_empty());
        }
    }
}
