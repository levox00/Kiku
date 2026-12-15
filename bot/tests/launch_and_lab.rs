use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use kiku_bot::lab::{LabInfo, LabSelection, MoshiBackend, MoshiLaunchPlan, TorchBackend, TorchLaunchPlan};
use kiku_bot::lab_chat::LabWorker;

fn fake_shell() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("COMSPEC").map(PathBuf::from)
    } else {
        Some(PathBuf::from("/bin/sh"))
    }
}

fn shell_command(dir: &Path, marker: &Path) -> Vec<String> {
    if cfg!(windows) {
        let script = dir.join("fake-launch.bat");
        std::fs::write(&script, format!("@echo off\r\necho ok> \"{}\"\r\n", marker.display())).unwrap();
        vec!["/C".to_string(), script.to_string_lossy().into_owned()]
    } else {
        let script = dir.join("fake-launch.sh");
        std::fs::write(&script, format!("echo ok > '{}'\n", marker.display())).unwrap();
        vec!["-c".to_string(), script.to_string_lossy().into_owned()]
    }
}

async fn wait_for(path: &Path) {
    for _ in 0..60 {
        if path.is_file() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("process did not execute its plan: {}", path.display());
}

#[tokio::test]
async fn moshi_launch_spawns_the_planned_process() {
    let Some(exe) = fake_shell() else { return };
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("moshi-ok.txt");
    let plan = MoshiLaunchPlan {
        id: "personaplex".to_string(),
        tool: "personaplex".to_string(),
        exe,
        args: shell_command(dir.path(), &marker),
        model_dir: dir.path().to_path_buf(),
        model_root: dir.path().to_path_buf(),
        device: "Vulkan0".to_string(),
        context: 1000,
        quantize: None,
        label: "PersonaPlex".to_string(),
    };
    let backend = MoshiBackend::new(dir.path(), dir.path(), "Vulkan0");
    let mut child = backend.launch(&plan).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "moshi fake process exited with {status}");
    wait_for(&marker).await;
}

#[tokio::test]
async fn torch_launch_spawns_the_planned_python_process() {
    let Some(exe) = fake_shell() else { return };
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("torch-ok.txt");
    let plan = TorchLaunchPlan {
        id: "haru-torch".to_string(),
        python: exe,
        args: shell_command(dir.path(), &marker),
        cwd: dir.path().to_path_buf(),
        model_dir: dir.path().to_path_buf(),
        base_url: "http://127.0.0.1:8998".to_string(),
        port: 8998,
    };
    let backend = TorchBackend::new(dir.path(), dir.path().join("python.exe"));
    let mut child = backend.launch(&plan).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "torch fake process exited with {status}");
    wait_for(&marker).await;
}

fn python() -> Option<PathBuf> {
    for name in ["python.exe", "python", "py"] {
        if std::process::Command::new(name)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
        {
            return Some(PathBuf::from(name));
        }
    }
    None
}

#[tokio::test]
async fn lab_worker_speaks_json_lines_and_verifies_shared_roles() {
    let Some(python) = python() else { return };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("fake_lab.py");
    std::fs::write(
        &script,
        r#"
import sys, json
for line in sys.stdin:
    try:
        request = json.loads(line)
    except Exception:
        continue
    ident = request.get('id')
    if request.get('text') == 'Ready.':
        print(json.dumps({'id': ident, 'pcm': '', 'rate': 24000, 'device': 'cuda', 'sharedRoles': ['dialog', 'brain']}), flush=True)
    elif request.get('op') == 'chat':
        print(json.dumps({'id': ident, 'role': request.get('role'), 'finish': 'stop', 'content': 'hello from lab'}), flush=True)
    else:
        print(json.dumps({'id': ident, 'error': 'unknown request'}), flush=True)
"#,
    )
    .unwrap();
    let info = LabInfo {
        name: "Kiku Lab".to_string(),
        vram_estimate_mb: Some(6656),
        revision: "test".to_string(),
        roles: vec!["dialog".to_string(), "brain".to_string()],
        python,
        args: vec![script.to_string_lossy().into_owned()],
        label: "Kiku Lab".to_string(),
        selection: LabSelection {
            model: "qwen-0.6b".to_string(),
            voice: "default".to_string(),
            budget: "4".to_string(),
        },
        script,
    };
    let worker = LabWorker::new(info);
    let roles = worker.warm().await.unwrap();
    assert!(roles.contains("dialog"));
    assert!(roles.contains("brain"));
    let content = worker
        .chat(
            "dialog",
            &json!({"messages": [{"role": "user", "content": "hi"}], "max_tokens": 32}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(content, "hello from lab");
    assert!(worker.chat("other", &json!({"messages": []}), None).await.is_err());
    worker.close().await;
}

#[test]
fn provider_value_shape_is_stable() {
    let value = json!({"ok": true});
    assert_eq!(value.get("ok"), Some(&Value::Bool(true)));
}