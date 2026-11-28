use super::*;
use serde_json::Value;
unsafe extern "C" {
    fn nativeCapture(wid: u32, fps: i32, edge: i32) -> i32;
}
pub fn native(args: &[String]) -> Result<()> {
    let (id, fps, edge) = match args {
        [action] if action == "list" => (0, 0, 0),
        [id, fps, edge] => {
            let values = (
                id.parse::<u32>()?,
                parse_fps(fps)? as i32,
                edge.parse::<i32>()?,
            );
            ensure!(
                values.0 != 0 && (64..=MAX as i32).contains(&values.2),
                "invalid capture arguments"
            );
            values
        }
        _ => bail!("invalid capture request"),
    };
    // The native helper runs on the process's main thread and owns the Cocoa run loop.
    ensure!(
        unsafe { nativeCapture(id, fps, edge) } == 0,
        "macOS capture unavailable"
    );
    Ok(())
}
pub async fn list() -> Result<Vec<(String, String)>> {
    let out = helper()?
        .args(["_capture", "list"])
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let windows: Vec<Value> = serde_json::from_slice(&out.stdout)?;
    Ok(windows
        .iter()
        .filter_map(|v| Some((v["ID"].as_str()?.into(), v["Title"].as_str()?.into())))
        .collect())
}
pub async fn stream(id: String, fps: u32, edge: usize, out: Output) -> Result<()> {
    let mut cmd = helper()?;
    cmd.args(["_capture", &id, &fps.to_string(), &edge.to_string()]);
    pump(cmd, out).await
}
