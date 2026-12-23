//! The updater's WinHTTP client against the real GitHub (docs/spec.md, Milestone 19, "Tests").
//! Nothing is written to disk or run.

use std::ops::ControlFlow;

use penssh_core::update::http::Client;
use penssh_core::update::release::{LatestRelease, Version};
use penssh_core::update::verify::verify;
use sha2::{Digest, Sha256};

#[test]
#[ignore = "asks the real GitHub and downloads the latest zip (about 10 MB) into memory"]
fn the_latest_release_is_found_and_its_zip_has_the_digest_github_gives() {
    let client = Client::new().unwrap();
    let oldest = Version::parse("0.0.0").unwrap();
    let found = penssh_core::update::check(&client, oldest, &mut |_| ControlFlow::Continue(()));
    let Ok(LatestRelease::Newer(release)) = found else {
        panic!("no usable release: {found:?}");
    };

    let mut last_progress = 0;
    let zip = client
        .download(&release, &mut |received| {
            assert!(received >= last_progress);
            last_progress = received;
            ControlFlow::Continue(())
        })
        .unwrap();
    println!("PenSSH {}: {} bytes", release.version(), zip.len());
    assert_eq!(last_progress, release.size());
    assert_eq!(Sha256::digest(&zip).as_slice(), release.sha256());
}

#[test]
#[ignore = "asks the real GitHub and downloads the latest zip (about 10 MB) into memory"]
fn the_zip_that_our_release_workflow_makes_passes_every_check() {
    let client = Client::new().unwrap();
    let oldest = Version::parse("0.0.0").unwrap();
    let found = penssh_core::update::check(&client, oldest, &mut |_| ControlFlow::Continue(()));
    let Ok(LatestRelease::Newer(release)) = found else {
        panic!("no usable release: {found:?}");
    };
    let zip = client
        .download(&release, &mut |_| ControlFlow::Continue(()))
        .unwrap();
    assert_eq!(verify(&release, zip).err(), None);
}
