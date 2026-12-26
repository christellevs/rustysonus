//! Asks the system to run a thread on time. Every millisecond a packet waits for a busy computer
//! would otherwise end up as extra delay. Being refused does no harm.

#[cfg(target_vendor = "apple")]
#[allow(deprecated)]
pub fn hurry() {
    use libc::*;
    let mut base = mach_timebase_info { numer: 0, denom: 0 };
    unsafe {
        mach_timebase_info(&mut base);
        let ticks = |us: u64| (us * 1000 * base.denom.max(1) as u64 / base.numer.max(1) as u64) as u32;
        // Wakes about every 2.5 ms, for a moment.
        let mut p = thread_time_constraint_policy_data_t { period: ticks(2500), computation: ticks(500), constraint: ticks(1500), preemptible: 1 };
        thread_policy_set(pthread_mach_thread_np(pthread_self()), THREAD_TIME_CONSTRAINT_POLICY as _, &raw mut p as thread_policy_t, THREAD_TIME_CONSTRAINT_POLICY_COUNT);
    }
}

#[cfg(windows)]
pub fn hurry() {
    #[link(name = "avrt")]
    unsafe extern "system" {
        fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> *mut std::ffi::c_void;
    }
    let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
    // The system takes this back when the thread ends.
    unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut 0) };
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn hurry() {
    unsafe {
        let p = libc::sched_param { sched_priority: 10 };
        if libc::sched_setscheduler(0, libc::SCHED_RR, &p) != 0 {
            libc::setpriority(libc::PRIO_PROCESS, 0, -19);
        }
    }
}

#[cfg(not(any(target_vendor = "apple", windows, target_os = "linux", target_os = "android")))]
pub fn hurry() {}
