use stardust::{
    Error, Limits, Sandbox, Storage, Value,
    files::{self, Permissions, Request},
};
use std::sync::mpsc::{Receiver, sync_channel};

const ALL: Permissions = Permissions {
    pick_text: true,
    pick_files: true,
    save_text: true,
    save_bytes: true,
};

fn setup(grants: Permissions) -> (Sandbox, Receiver<Request>) {
    let (tx, rx) = sync_channel(1);
    let mut vm = Sandbox::new(Limits::default()).unwrap();
    files::install(&mut vm, grants, 4, tx).unwrap();
    (vm, rx)
}

#[test]
fn no_ambient_grants() {
    for grants in [
        Permissions::default(),
        Permissions {
            pick_files: true,
            ..Default::default()
        },
    ] {
        let (mut vm, rx) = setup(grants);
        assert!(vm.eval("host.pickFile(1)").is_err());
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn filters_and_owned_data() {
    let (mut vm, rx) = setup(ALL);
    vm.eval("host.pickFile(1)").unwrap();
    assert_eq!(rx.try_recv().unwrap(), Request::PickText { id: 1 });
    vm.eval("host.pickFiles(2, '.MP3, .wav, *.*, ../a', true)")
        .unwrap();
    assert_eq!(
        rx.try_recv().unwrap(),
        Request::PickFiles {
            id: 2,
            extensions: vec!["mp3".into(), "wav".into()],
            multiple: true
        }
    );
    vm.eval("host.saveFile(3, 'msg.txt', 'test')").unwrap();
    assert_eq!(
        rx.try_recv().unwrap(),
        Request::SaveText {
            id: 3,
            suggested_name: "msg.txt".into(),
            text: "test".into()
        }
    );
    vm.eval("host.saveBytes(4,'a.zip',new Uint8Array([1,2]))")
        .unwrap();
    drop(vm);
    assert_eq!(
        rx.try_recv().unwrap(),
        Request::SaveBytes {
            id: 4,
            suggested_name: "a.zip".into(),
            bytes: vec![1, 2]
        }
    );
}

#[test]
fn rejects_device_names_for_text_and_binary_saves() {
    for name in [
        "CON",
        "prn.txt",
        "Aux",
        "NUL .zip",
        "COM1",
        "COM0",
        "LPT0.txt",
        "lpt9",
        "LPT¹.bin",
        "CONIN$",
        "conout$",
    ] {
        for call in [
            format!("host.saveFile(1,'{name}','')"),
            format!("host.saveBytes(1,'{name}',new Uint8Array([1]))"),
        ] {
            let (mut vm, rx) = setup(ALL);
            assert!(
                matches!(vm.eval(&call), Err(Error::Host(reason)) if reason == "reserved file name"),
                "{name}"
            );
            assert!(rx.try_recv().is_err());
        }
    }
    for name in ["COM10", "auxiliary.txt", "my.con"] {
        let (mut vm, rx) = setup(ALL);
        vm.eval(&format!("host.saveFile(1,'{name}','')")).unwrap();
        assert!(rx.try_recv().is_ok());
    }
}

#[test]
fn rejects_invalid_arguments_and_overflow() {
    for code in [
        r#"host.saveFile(1, '../foo', '')"#,
        r#"host.saveFile(1, 'C:\\foo', '')"#,
        "host.saveFile(1,'a','12345')",
        "host.saveBytes(1,'b',new Uint8Array([1,2,3,4,5]))",
        "host.pickFile(-1)",
        "host.pickFile(1.5)",
        "host.pickFile(4294967296)",
        "host.pickFiles(1, '.jpg', 'false')",
        "host.saveFile(1, 'a', 42)",
    ] {
        let (mut vm, rx) = setup(ALL);
        assert!(matches!(vm.eval(code), Err(Error::Host(_))), "{code}");
        assert!(rx.try_recv().is_err());
    }
    let (mut vm, rx) = setup(ALL);
    vm.eval("host.pickFile(1)").unwrap();
    assert!(
        matches!(vm.eval("host.pickFile(2)"), Err(Error::Host(reason)) if reason == "file request queue full")
    );
    assert_eq!(rx.try_recv().unwrap(), Request::PickText { id: 1 });
    assert!(rx.try_recv().is_err());
}

#[test]
fn rejects_deceptive_names() {
    for name in [
        "report\u{202E}fdp.exe",
        "x\u{200B}.txt",
        "a\u{FEFF}b",
        "a\u{2028}b",
        "a\u{2029}b",
        "a\u{2215}b.txt",
        "a\u{2044}b.txt",
        "a\u{FF0F}b.txt",
        "a\u{FF3C}b.txt",
        ".bashrc",
        " lead.txt",
    ] {
        for call in [
            format!("host.saveFile(1,{name:?},'')"),
            format!("host.saveBytes(1,{name:?},new Uint8Array([1]))"),
        ] {
            let (mut vm, rx) = setup(ALL);
            assert!(
                matches!(vm.eval(&call), Err(Error::Host(reason)) if reason == "invalid file name"),
                "{name:?}"
            );
            assert!(rx.try_recv().is_err());
        }
    }
    let (mut vm, rx) = setup(ALL);
    vm.eval("host.saveFile(1,'résumé 2.txt','')").unwrap();
    assert!(rx.try_recv().is_ok());
}

#[test]
fn rejects_empty_filter_and_duplicate_ids() {
    for accept in [".!!", "", "*.*, ../a"] {
        let (mut vm, rx) = setup(ALL);
        assert!(
            matches!(vm.eval(&format!("host.pickFiles(7, {accept:?}, false)")), Err(Error::Host(reason)) if reason == "empty file filter"),
            "{accept}"
        );
        assert!(rx.try_recv().is_err());
    }
    for code in [
        "host.pickFile(5)",
        "host.pickFiles(5, '.txt', false)",
        "host.saveFile(5, 'a.txt', '')",
        "host.saveBytes(5, 'a.bin', new Uint8Array([1]))",
    ] {
        // A host error closes the sandbox, so each probe gets a fresh one.
        let (mut vm, rx) = setup(ALL);
        vm.eval("host.pickFile(5)").unwrap();
        assert_eq!(rx.try_recv().unwrap(), Request::PickText { id: 5 });
        assert!(
            matches!(vm.eval(code), Err(Error::Host(reason)) if reason == "duplicate file request ID"),
            "{code}"
        );
        assert!(rx.try_recv().is_err());
    }
    let (mut vm, rx) = setup(ALL);
    vm.eval("host.pickFile(5)").unwrap();
    rx.try_recv().unwrap();
    vm.eval("host.pickFile(6)").unwrap();
    assert_eq!(rx.try_recv().unwrap(), Request::PickText { id: 6 });
}

#[test]
fn storage_is_private_and_quota_checked() {
    let mut first = Sandbox::new(Limits::default()).unwrap();
    let mut second = Sandbox::new(Limits::default()).unwrap();
    let saved = Storage::install(&mut first, "{}".into(), 8).unwrap();
    Storage::install(&mut second, "{}".into(), 8).unwrap();
    first.eval(r#"host.writeStorage('{"n":42}')"#).unwrap();
    assert!(matches!(second.eval("host.readStorage()"), Ok(Value::String(text)) if text == "{}"));
    assert!(matches!(
        first.eval(r#"host.writeStorage('{"n":123}')"#),
        Err(Error::Host(_))
    ));
    drop(first);
    let mut restored = Sandbox::new(Limits::default()).unwrap();
    assert!(Storage::install(&mut restored, r#"{"n":123}"#.into(), 8).is_err());
    Storage::install(&mut restored, saved.snapshot(), 8).unwrap();
    assert!(
        matches!(restored.eval("host.readStorage()"), Ok(Value::String(text)) if text == r#"{"n":42}"#)
    );
}
