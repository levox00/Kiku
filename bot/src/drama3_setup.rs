//! Rust replacement for `setup/configure-drama3.mjs`.
//!
//! Registers a trusted Fish Speech checkout for the optional Drama 3/S2-Pro
//! workers. It never installs packages, downloads weights or edits selections.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Map, Value};

#[derive(Debug, Clone)]
pub struct RegisterOptions {
    pub python: PathBuf,
    pub paths: Vec<PathBuf>,
    pub weights: Option<PathBuf>,
    pub codec: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub model: String,
    pub sdds: Vec<PathBuf>,
}

struct Spec {
    model: &'static str,
    script: &'static str,
    config: &'static str,
    revision: &'static str,
    s2: bool,
}

const DRAMA3: Spec = Spec {
    model: "drama-3",
    script: "drama3_worker.py",
    config: "drama3-local.json",
    revision: "78e5ab79e49aa9a25abe8799eff2c4d73a1c3216",
    s2: false,
};

const S2PRO: Spec = Spec {
    model: "s2-pro",
    script: "s2pro_worker.py",
    config: "s2pro-local.json",
    revision: "1de9996b6be38b745688de084d87a5633f714e4e",
    s2: true,
};

fn fail<T>(message: impl Into<String>) -> Result<T, String> {
    Err(message.into())
}

fn absolute(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn drama_env(paths: &[PathBuf]) -> Vec<(String, String)> {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let python_path = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(separator);
    let mut env = vec![("PYTHONPATH".to_string(), python_path)];
    let triton_home = std::env::var("TRITON_HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("LOCALAPPDATA")
                .ok()
                .map(|base| format!("{base}/Temp/triton"))
        });
    if let Some(home) = triton_home {
        env.push(("TRITON_HOME".to_string(), home.clone()));
        env.push(("TRITON_CACHE_DIR".to_string(), home));
    }
    env
}

fn parse_spec(model: &str) -> Result<&'static Spec, String> {
    match model {
        "drama-3" => Ok(&DRAMA3),
        "s2-pro" => Ok(&S2PRO),
        _ => fail("Choose --model drama-3 or --model s2-pro."),
    }
}

fn read_profile(path: &Path) -> Option<Value> {
    let body = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&body).ok()?;
    value.as_object()?;
    Some(value)
}

fn write_profile(path: &Path, profile: &Value) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| "Invalid profile path.".to_string())?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let temp = path.with_extension(format!(
        "tmp-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::write(&temp, serde_json::to_string_pretty(profile).map_err(|e| e.to_string())?)
        .map_err(|error| error.to_string())?;
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.to_string());
    }
    Ok(())
}

/// Register a Fish Speech checkout and write the worker profile.
pub fn register(root: &Path, options: &RegisterOptions) -> Result<PathBuf, String> {
    let spec = parse_spec(&options.model)?;
    if options.sdds.len() > 2 {
        return fail("Use one or two --ssd folders.");
    }
    if !options.sdds.is_empty() && (spec.s2 || options.weights.is_none()) {
        return fail("Use one or two --ssd folders with --model drama-3 and --weights.");
    }
    if options.codec.is_some() && (spec.s2 == false || options.weights.is_none()) {
        return fail("Use --codec only with --model s2-pro and --weights.");
    }
    let python = absolute(&options.python);
    let paths: Vec<PathBuf> = options.paths.iter().map(|path| absolute(path)).collect();
    if !python.is_file() || paths.is_empty() || !paths.iter().all(|path| path.exists()) {
        return fail("Provide --python and --fish for your local Python and Fish Speech checkout. See VOICE-MODELS.md.");
    }
    let last = paths.last().expect("non-empty");
    if !last
        .join("fish_speech")
        .join("models")
        .join("text2semantic")
        .join("fish_omni")
        .join("generate.py")
        .is_file()
    {
        return fail("The Fish Speech checkout is missing fish_omni/generate.py.");
    }
    if spec.s2
        && !last
            .join("fish_speech")
            .join("models")
            .join("text2semantic")
            .join("llama.py")
            .is_file()
    {
        return fail("The Fish Speech checkout is missing llama.py for S2-Pro.");
    }
    let script = root.join("setup").join(spec.script);
    if !script.is_file() {
        return fail(format!("Missing {}", script.display()));
    }
    let env = drama_env(&paths);
    let status = Command::new(&python)
        .args(["-B", "-P", script.to_string_lossy().as_ref(), "--check"])
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| format!("Could not run the Fish Speech runtime check: {error}"))?;
    if !status.success() {
        return fail("Fish Speech runtime check failed. Studio settings unchanged.");
    }

    let dest = options.data_dir.join(spec.config);
    let previous = read_profile(&dest);
    let mut profile = Map::new();
    profile.insert("revision".to_string(), Value::from(spec.revision));
    profile.insert(
        "python".to_string(),
        Value::from(python.to_string_lossy().to_string()),
    );
    profile.insert(
        "paths".to_string(),
        Value::Array(paths.iter().map(|path| Value::from(path.to_string_lossy().to_string())).collect()),
    );
    if let Some(weights) = &options.weights {
        let weights = absolute(weights);
        if !weights.is_dir() {
            return fail("The weights directory does not exist.");
        }
        profile.insert(
            "weights".to_string(),
            Value::from(weights.to_string_lossy().to_string()),
        );
        if let Some(codec) = &options.codec {
            let codec = absolute(codec);
            if !codec.is_file() {
                return fail("The codec file does not exist.");
            }
            profile.insert(
                "codec".to_string(),
                Value::from(codec.to_string_lossy().to_string()),
            );
        }
        if !options.sdds.is_empty() {
            let ruby = Command::new(&python)
                .args(["-B", "-P", script.to_string_lossy().as_ref(), "--prepare-ssd"])
                .arg(weights.to_string_lossy().as_ref())
                .args(options.sdds.iter().map(|path| path.to_string_lossy().into_owned()))
                .envs(env.iter().map(|(key, value)| (key, value)))
                .stdin(Stdio::null())
                .stderr(Stdio::inherit())
                .output()
                .map_err(|error| format!("SSD preparation failed: {error}"))?;
            if !ruby.status.success() {
                return fail("SSD preparation failed. Studio settings unchanged.");
            }
            let stripes: Value = serde_json::from_slice(&ruby.stdout)
                .map_err(|_| "SSD preparation returned invalid JSON.".to_string())?;
            profile.insert("stripes".to_string(), stripes);
        } else if let Some(previous) = &previous {
            if previous.get("revision").and_then(Value::as_str) == Some(spec.revision)
                && previous.get("stripes").is_some()
            {
                profile.insert("stripes".to_string(), previous["stripes"].clone());
            }
        }
    } else if let Some(previous) = &previous {
        if previous.get("revision").and_then(Value::as_str) == Some(spec.revision) {
            if let Some(stripes) = previous.get("stripes") {
                profile.insert("stripes".to_string(), stripes.clone());
            }
        }
    }
    write_profile(&dest, &Value::Object(profile.clone()))?;
    println!("{} runtime configured. Restart Studio and the bot to refresh the model library.", spec.model);
    Ok(dest)
}

/// Parse `setup drama3` arguments after the subcommand.
pub fn parse_args(root: &Path, args: &[String]) -> Result<RegisterOptions, String> {
    let mut model = "drama-3".to_string();
    let mut python = root
        .join(".venv-drama3")
        .join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    let mut fish = root.join("vendor").join("fish-speech");
    let mut packages: Vec<PathBuf> = Vec::new();
    let mut weights = None;
    let mut codec = None;
    let mut data_dir = root.join("data").join("companion-studio");
    let mut sdds = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let key = args[index].as_str();
        let mut value = || -> Result<String, String> {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("Missing value for {key}."))
        };
        match key {
            "--model" => model = value()?,
            "--python" => python = PathBuf::from(value()?),
            "--fish" => fish = PathBuf::from(value()?),
            "--weights" => weights = Some(PathBuf::from(value()?)),
            "--codec" => codec = Some(PathBuf::from(value()?)),
            "--data" => data_dir = PathBuf::from(value()?),
            "--packages" => packages.push(PathBuf::from(value()?)),
            "--ssd" => sdds.push(PathBuf::from(value()?)),
            other => return fail(format!("Unknown drama3 option {other}.")),
        }
        index += 1;
    }
    let mut paths = packages;
    paths.push(fish);
    Ok(RegisterOptions {
        python,
        paths,
        weights,
        codec,
        data_dir,
        model,
        sdds,
    })
}