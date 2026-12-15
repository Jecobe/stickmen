//! Activities: what a figure is doing, written as `async fn`s where each
//! `frame().await` is one frame (the Python version used generators and `yield`).
//!
//! While a figure's activity is polled, `cx()` gives it the figure and the
//! world. Never keep the references from `cx()` across an `.await`: fetch them
//! again after every await (the figure is moved out of the world while it runs).
//!
//! Cleanup that Python did in `finally:` blocks is done with `OnDrop`: the
//! closure runs on the world (by figure/structure id) once the activity ends or
//! is replaced, whichever thread that happens on.
use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use crate::figure::Figure;
use crate::poses::Pose;
use crate::world::World;

pub type Act = Pin<Box<dyn Future<Output = ()> + Send>>;

/// An activity as stored in a figure. Only ever touched through `&mut`, so it
/// is fine to share the figure (read-only) between the physics threads.
pub struct ActCell(pub Act);
unsafe impl Sync for ActCell {}
pub type Cleanup = Box<dyn FnOnce(&mut World) + Send>;

thread_local! {
    static CUR: Cell<(*mut Figure, *mut World)> = const { Cell::new((std::ptr::null_mut(), std::ptr::null_mut())) };
}

static CLEANUPS: Mutex<Vec<Cleanup>> = Mutex::new(Vec::new());

/// The figure whose activity is running, and the world. Only valid inside an
/// activity, and only until the next `.await`.
#[allow(clippy::mut_from_ref)]
pub fn cx() -> (&'static mut Figure, &'static mut World) {
    CUR.with(|c| {
        let (f, w) = c.get();
        assert!(!f.is_null(), "cx() called outside an activity");
        unsafe { (&mut *f, &mut *w) }
    })
}

pub fn fig() -> &'static mut Figure {
    cx().0
}

pub fn world() -> &'static mut World {
    cx().1
}

/// Runs `f` with `fig`/`w` set as the current context (used to call helpers
/// written for activities from ordinary code, e.g. think()).
pub fn with_cx<R>(fig: &mut Figure, w: &mut World, f: impl FnOnce() -> R) -> R {
    let prev = CUR.with(|c| c.replace((fig as *mut Figure, w as *mut World)));
    let r = f();
    CUR.with(|c| c.set(prev));
    r
}

/// One frame.
pub struct Frame(bool);

impl Future for Frame {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            Poll::Pending
        }
    }
}

pub fn frame() -> Frame {
    Frame(false)
}

fn noop_waker() -> Waker {
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
}

/// Advance the figure's activity by one frame. Handles an activity that starts
/// another one (the old one is dropped after it yields).
pub fn poll_act(f: &mut Figure, w: &mut World) {
    let Some(ActCell(mut act)) = f.act.take() else { return };
    let generation = f.act_gen;
    let waker = noop_waker();
    let mut ctx = Context::from_waker(&waker);
    let done = with_cx(f, w, || act.as_mut().poll(&mut ctx).is_ready());
    if f.act_gen == generation {
        if done {
            f.act_name = "";
        } else {
            f.act = Some(ActCell(act));
        }
    } // else: it handed over to a new activity; `act` (the old one) is dropped here
}

/// Runs a closure on the world when dropped (the activity's `finally:`).
pub struct OnDrop(Option<Cleanup>);

impl OnDrop {
    pub fn new(f: impl FnOnce(&mut World) + Send + 'static) -> OnDrop {
        OnDrop(Some(Box::new(f)))
    }
    /// Don't run it after all.
    pub fn cancel(&mut self) {
        self.0 = None;
    }
}

impl Drop for OnDrop {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            CLEANUPS.lock().unwrap().push(f);
        }
    }
}

pub fn take_cleanups() -> Vec<Cleanup> {
    std::mem::take(&mut *CLEANUPS.lock().unwrap())
}

pub fn boxed<F: Future<Output = ()> + Send + 'static>(f: F) -> Act {
    Box::pin(f)
}

// ------------------------------------------------------------ common helpers
#[derive(Clone, Copy, Default)]
pub struct HoldOpt {
    pub k: Option<f32>,
    pub vx: f32,
    pub anchor_hip: bool,
    pub watch: bool,
    pub turn: bool,
    pub zeta: Option<f32>,
}

pub const HO: HoldOpt = HoldOpt { k: None, vx: 0.0, anchor_hip: false, watch: false, turn: true, zeta: None };

/// Hold a pose (a function of the figure's clock) for `dur` seconds.
pub async fn hold_opt(dur: f32, pose: impl Fn(f32) -> Pose + Send, o: HoldOpt) {
    let mut t = 0.0;
    while t < dur {
        {
            let (f, w) = cx();
            f.target = pose(f.t);
            if let Some(k) = o.k {
                f.k = k;
            }
            if let Some(z) = o.zeta {
                f.zeta = z;
            }
            if o.anchor_hip {
                f.anchor_hip = true;
            }
            if o.watch {
                f.watch_cursor(w, 7.0, o.turn);
            }
            if f.mode == crate::modes::GROUND {
                f.vx = o.vx;
            }
        }
        frame().await;
        t += fig().dt;
    }
}

pub async fn hold(dur: f32, pose: impl Fn(f32) -> Pose + Send) {
    hold_opt(dur, pose, HO).await
}

pub async fn hold_k(dur: f32, pose: impl Fn(f32) -> Pose + Send, k: f32) {
    hold_opt(dur, pose, HoldOpt { k: Some(k), ..HO }).await
}

pub async fn hold_kz(dur: f32, pose: impl Fn(f32) -> Pose + Send, k: f32, zeta: f32) {
    hold_opt(dur, pose, HoldOpt { k: Some(k), zeta: Some(zeta), ..HO }).await
}
