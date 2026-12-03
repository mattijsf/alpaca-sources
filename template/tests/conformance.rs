// SPDX-License-Identifier: GPL-3.0-or-later

//! Verifies that [`TemplateSource`] passes the conformance suite both directly and over
//! the desktop plugin wire protocol.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use alpaca_source_template::TemplateSource;
use alpaca_sources_conformance::Limits;

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "alpaca-template-test-{tag}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn template_source_passes_conformance_directly() {
    let source = TemplateSource::new();
    let failures = alpaca_sources_conformance::check(&source, &Limits::default());
    assert!(failures.is_empty(), "conformance failures:\n{failures:#?}");
}

#[test]
fn compiled_plugin_binary_passes_conformance_via_find() {
    let root = scratch_dir("plugin");
    let folder = root.join("template");
    fs::create_dir_all(&folder).unwrap();

    let exe = PathBuf::from(env!("CARGO_BIN_EXE_alpaca-source-template"));
    let dest = folder.join(exe.file_name().unwrap());
    fs::copy(&exe, &dest).unwrap();
    fs::write(
        folder.join("source.txt"),
        "name\tExample Source\nkind\tplugin\napi\t1.2\nrun\talpaca-source-template\n",
    )
    .unwrap();

    let found = alpaca_sources::find(&root, None);
    assert_eq!(found.len(), 1, "expected 1 discovered plugin");
    let failures = alpaca_sources_conformance::check(found[0].as_ref(), &Limits::default());
    assert!(
        failures.is_empty(),
        "plugin conformance failures:\n{failures:#?}"
    );
    drop(found);
    let _ = fs::remove_dir_all(&root);
}
