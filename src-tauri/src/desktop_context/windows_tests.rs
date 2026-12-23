//! Windows console programs can briefly cover a GUI app and trigger another
//! focus poll on exit. Count process starts, including children already gone.
use super::{context, gateway_and_mask, network_fingerprint};
use std::{env, net::Ipv4Addr, os::windows::process::CommandExt, process::Command};
use windows::core::Owned;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    QueryInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows::Win32::System::Threading::{GetCurrentProcess, CREATE_NO_WINDOW};

fn starts(job: HANDLE) -> u32 {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: the job is live and the buffer matches the requested accounting class.
    unsafe {
        QueryInformationJobObject(
            Some(job),
            JobObjectBasicAccountingInformation,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of_val(&info) as u32,
            None,
        )
        .unwrap();
    }
    info.TotalProcesses
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "Isolate this test and check the counter with a known child."
)]
fn background_checks_start_no_processes() {
    const CHILD: &str = "ARIA_TEST_ISOLATED_BACKGROUND_CHECKS";
    const DONE: &str = "isolated background checks complete";
    let exe = env::current_exe().unwrap();
    if env::var_os(CHILD).is_none() {
        // Run alone so other tests can't affect the job or warm the SIP name cache.
        let output = Command::new(exe)
            .args([
                "--exact",
                "desktop_context::windows_tests::background_checks_start_no_processes",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && log.contains(DONE),
            "{log}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    // SAFETY: the unnamed job is owned here. Only this isolated test joins it.
    let job = unsafe {
        let job = Owned::new(CreateJobObjectW(None, None).unwrap());
        AssignProcessToJobObject(*job, GetCurrentProcess()).unwrap();
        job
    };
    let before = starts(*job);
    // Prove the counter detects a short-lived process even after it exits.
    let control = Command::new(exe)
        .arg("--help")
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .unwrap();
    assert!(control.status.success());
    let baseline = starts(*job);
    // Windows may also count a console host. Require a detected start here,
    // but still require exactly zero new processes during the app probes.
    assert!(baseline > before, "the process counter missed the control");

    let _ = crate::sip::builder::user_agent();
    for _ in 0..3 {
        let _ = context();
        let _ = network_fingerprint("test-extension");
        // Cover the route lookup even on a runner without a default route.
        let _ = gateway_and_mask(Ipv4Addr::LOCALHOST);
    }
    assert_eq!(
        starts(*job) - baseline,
        0,
        "SIP registration and handoff checks must stay in process on Windows"
    );
    println!("{DONE}");
}
