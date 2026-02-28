use std::{
    alloc::Layout,
    mem::{forget, transmute},
    task::{RawWaker, RawWakerVTable, Waker},
    thread::{Thread, current, park, park_timeout},
    time::{Duration, Instant},
};

#[allow(dead_code)]
const THREAD_LAYOUT_ASSERT: () = {
    let thread: Layout = Layout::new::<Thread>();
    let ptr: Layout = Layout::new::<*const ()>();
    assert!(
        thread.size() == ptr.size() && thread.align() == ptr.align(),
        "Cannot transmute between `Thread` and `*const ()` because their layouts differ."
    );
};

pub static THREAD_WAKER_VTABLE: &RawWakerVTable = &RawWakerVTable::new(
    #[inline]
    |data| {
        RawWaker::new(
            unsafe { transmute(transmute::<_, &Thread>(&data).clone()) },
            THREAD_WAKER_VTABLE,
        )
    },
    #[inline]
    |data| unsafe { transmute::<_, Thread>(data) }.unpark(),
    #[inline]
    |data| unsafe { transmute::<_, &Thread>(&data) }.unpark(),
    #[inline]
    |data| _ = unsafe { transmute::<_, Thread>(data) },
);

/// Parks the current thread while expecting the token to already
/// be available so it can be cleared without incuring a delay
/// and avoid a later spurious wakeup.
///
/// # Blocks
/// Blocks the current thread until the token is available.
/// The delay is soft-capped by `timeout`, so long as `timout`
/// is nonzero and we are not running under miri. `if cfg!(miri) || timeout.is_zero() { park() }`
///
/// # Panics
/// Panics if `timeout` is nonzero and the token fails to be available before it is reached.
/// May also erroneously think `timeout` is reached and panic when unparked
/// *just* before it due to both monotonicity bugs and the additional delay of waking up.
#[inline]
pub fn park_expect_token(timeout: Duration) {
    if cfg!(miri) || timeout.is_zero() {
        park();
    } else {
        let start = Instant::now();
        park_timeout(timeout);
        let dur = start.elapsed();
        assert!(dur < timeout);
    }
}
#[inline]
pub const fn thread_to_waker(thread: Thread) -> Waker {
    unsafe { Waker::from_raw(RawWaker::new(transmute(thread), THREAD_WAKER_VTABLE)) }
}
#[inline]
pub fn waker_was_thread(waker: &Waker) -> bool {
    waker.vtable() == THREAD_WAKER_VTABLE
}
#[inline]
pub fn try_waker_to_thread(waker: Waker) -> Option<Thread> {
    waker_was_thread(&waker).then(|| {
        let data = waker.data();
        forget(waker);
        unsafe { transmute(data) }
    })
}
#[inline]
pub fn waker_to_thread(waker: Waker) -> Thread {
    try_waker_to_thread(waker).expect("Waker was not a Thread")
}

pub trait ThreadExt: Sized {
    fn try_from_waker(waker: Waker) -> Option<Self>;
    fn from_waker(waker: Waker) -> Self;
    fn to_waker(self) -> Waker;
}
impl ThreadExt for Thread {
    #[inline]
    fn try_from_waker(waker: Waker) -> Option<Self> {
        try_waker_to_thread(waker)
    }
    #[inline]
    fn from_waker(waker: Waker) -> Self {
        waker_to_thread(waker)
    }
    #[inline]
    fn to_waker(self) -> Waker {
        thread_to_waker(self)
    }
}
pub trait WakerExt {
    fn from_current() -> Self;
    fn from_thread(thread: Thread) -> Self;
    fn was_thread(&self) -> bool;
    fn try_to_thread(self) -> Option<Thread>;
    fn to_thread(self) -> Thread;
}
impl WakerExt for Waker {
    #[inline]
    fn from_current() -> Self {
        thread_to_waker(current())
    }
    #[inline]
    fn from_thread(thread: Thread) -> Self {
        thread_to_waker(thread)
    }
    #[inline]
    fn was_thread(&self) -> bool {
        waker_was_thread(self)
    }
    #[inline]
    fn try_to_thread(self) -> Option<Thread> {
        try_waker_to_thread(self)
    }
    #[inline]
    fn to_thread(self) -> Thread {
        waker_to_thread(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        task::Waker,
        thread::{current, scope},
        time::Duration,
    };

    #[test]
    fn recover_thread() {
        let t0 = current();
        let waker = Waker::from_current();
        let t1 = waker.to_thread();
        assert_eq!(t0.id(), t1.id());
    }

    #[test]
    fn clone_drop() {
        let waker0 = Waker::from_current();
        let waker1 = waker0.clone();
        assert!(waker0.will_wake(&waker1));
        assert!(waker1.will_wake(&waker0));
        // Thread clones point to same inner.
        assert_eq!(waker0.data(), waker1.data());
        drop(waker0);
        // Incorrect clone would make miri fail here.
        drop(waker1);
    }

    #[test]
    fn wake_self() {
        let waker = Waker::from_current();
        assert!(waker.will_wake(&waker));
        waker.wake();
        park_expect_token(Duration::from_millis(1));
    }

    #[test]
    fn wake_each_other() {
        let waker0 = Waker::from_current();
        scope(|s| {
            assert!(waker0.will_wake(&waker0));
            let waker1 = s
                .spawn(|| {
                    waker0.wake_by_ref();
                    park_expect_token(Duration::from_millis(1));
                })
                .thread()
                .clone()
                .to_waker();
            assert!(!waker0.will_wake(&waker1));
            park_expect_token(Duration::from_millis(1));
            waker1.wake_by_ref();
        })
    }
}
