//! Generate job descriptions only. The renderer never contacts a queue.
use super::{Plan, package::NAME};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path};

pub(super) struct Workers {
    pub executable: String,
    pub root: String,
}

fn safe(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && !s.chars().any(char::is_control)
        && !s.contains(['"', '<', '>', '{', '}'])
}

fn windows(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
    )
}

pub(super) fn text(p: &Path) -> Result<&str> {
    let s = p.to_str().context("Use a Unicode path for the job")?;
    Ok(s.strip_prefix(r"\\?\").filter(|s| windows(s)).unwrap_or(s))
}

fn write_json(dir: &Path, name: &str, data: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(data)?;
    bytes.push(b'\n');
    fs::write(dir.join(name), bytes)?;
    Ok(())
}

impl Workers {
    pub fn check(&self) -> Result<()> {
        let path = &self.executable;
        let root = &self.root;
        ensure!(
            safe(path) && safe(root),
            "Use single-line paths without quotes, angle brackets or braces"
        );
        let valid = if windows(path) {
            let share = root.strip_prefix(r"\\").is_some_and(|p| {
                !p.starts_with(['?', '.']) && p.split('\\').filter(|s| !s.is_empty()).count() >= 2
            });
            path.to_ascii_lowercase().ends_with(".exe") && (windows(root) || share)
        } else {
            path.starts_with('/')
                && root.starts_with('/')
                && !path.ends_with('/')
                && !path.contains('\\')
                && !root.contains('\\')
        };
        ensure!(
            valid,
            "Specify absolute paths for --executable and --worker-root on the same target OS"
        );
        Ok(())
    }

    pub fn generate(&self, staging: &Path, folder: &Path, plan: Plan) -> Result<()> {
        let win = windows(&self.executable);
        let target = if win {
            self.root.replace('/', "\\")
        } else {
            self.root.clone()
        };
        let root = target.trim_end_matches(['/', '\\']);
        let sep = if win { "\\" } else { "/" };
        let input = format!("{root}{sep}{NAME}");
        let output = format!("{root}{sep}frames");
        let first = plan.first;
        let last = plan.last;
        let chunk = plan.chunk;
        let range = if first == last {
            first.to_string()
        } else {
            format!("{first}-{last}")
        };
        let title = format!("M3WE {range} F");
        let padding = plan.digits();

        let classic = staging.join("deadline10");
        fs::create_dir(&classic)?;
        let job = format!(
            "Plugin=CommandLine\nName={title}\nFrames={range}\nChunkSize={chunk}\n\
            InitialStatus=Suspended\nOutputDirectory0={output}\nOutputFilename0={}.png\n",
            "#".repeat(padding)
        );
        // The CommandLine plug-in replaces the frame tokens, without a shell.
        let plugin = format!(
            "Executable={}\nArguments=--render-task \"{input}\" \"{output}\" <STARTFRAME> <ENDFRAME>\n\
            SingleFramesOnly=False\nShellExecute=False\n",
            self.executable
        );
        fs::write(classic.join("job_info.job"), job)?;
        fs::write(classic.join("plugin_info.job"), plugin)?;

        let cloud = staging.join("deadline-cloud");
        fs::create_dir(&cloud)?;
        // Each OpenJD task names the first frame of one contiguous chunk.
        // No list proportional to the duration and no frame outside the request.
        let final_start = first + (plan.tasks() - 1) * chunk;
        let starts = if final_start == first {
            first.to_string()
        } else {
            format!("{first}-{final_start}:{chunk}")
        };
        let (os, cpu) = if win {
            ("windows", "x86_64")
        } else {
            ("macos", "arm64")
        };
        let mut requirements = json!({"attributes":[
            {"name":"attr.worker.os.family","anyOf":[os]},
            {"name":"attr.worker.cpu.arch","anyOf":[cpu]}
        ]});
        if win {
            requirements["amounts"] = json!([{"name":"amount.worker.gpu","min":1}]);
        }
        let template = json!({
            "specificationVersion":"jobtemplate-2023-09",
            "name":title,
            "parameterDefinitions":[
                {"name":"Package","type":"PATH","objectType":"FILE","dataFlow":"IN"},
                {"name":"Output","type":"PATH","objectType":"DIRECTORY","dataFlow":"OUT"}
            ],
            "steps":[{
                "name":"Render",
                "hostRequirements":requirements,
                "parameterSpace":{"taskParameterDefinitions":[{"name":"First","type":"INT","range":starts}]},
                "script":{"actions":{"onRun":{
                    "command":self.executable,
                    "args":["--render-task","{{Param.Package}}","{{Param.Output}}","{{Task.Param.First}}"]
                }}}
            }]
        });
        // Job attachments and path mapping use workstation paths, even if
        // the Deadline 10 workers have another mount point.
        let local_input = folder.join(NAME);
        let local_output = folder.join("frames");
        let params = json!({"parameterValues":[
            {"name":"Package","value":text(&local_input)?},
            {"name":"Output","value":text(&local_output)?},
            {"name":"deadline:targetTaskRunStatus","value":"SUSPENDED"}
        ]});
        let assets = json!({"assetReferences":{
            "inputs":{"filenames":[text(&local_input)?],"directories":[]},
            "outputs":{"directories":[text(&local_output)?]},"referencedPaths":[]
        }});
        write_json(&cloud, "template.json", &template)?;
        write_json(&cloud, "parameter_values.json", &params)?;
        write_json(&cloud, "asset_references.json", &assets)?;
        write_json(
            staging,
            "job.json",
            &json!({
                "render":plan, "tasks":plan.tasks(), "padding":padding, "extension":"png",
                "executable":self.executable, "arguments":["--render-task",input,output,"{start}","{end}"]
            }),
        )
    }
}
