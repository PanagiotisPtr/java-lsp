use super::*;
pub(super) fn sbt(root: &Path, tmp: &Path, offline: bool) -> Result<Model> {
    if let Ok(model) = crate::bsp::import(root, offline) {
        return Ok(model);
    }
    let mut model = vec![];
    for (name, scope) in [("main", "Compile"), ("test", "Test")] {
        let output = tmp.join(name);
        let mut cmd = tool(root, "sbt", "sbt", offline);
        if offline {
            cmd.env("COURSIER_MODE", "offline");
        }
        cmd.current_dir(root)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(fs::File::create(&output)?);
        run(cmd
            .args(["-batch", "-Dsbt.color=false"])
            .arg(format!("export {scope} / externalDependencyClasspath")))?;
        let data = fs::read_to_string(output)?;
        let cp = data
            .lines()
            .rev()
            .find(|line| line.starts_with('/'))
            .ok_or("Missing sbt classpath")?;
        model.push(SourceSet {
            scope: name.into(),
            dir: root.into(),
            roots: vec![root.join("src").join(name)],
            classpath: std::env::split_paths(cp).collect(),
            deps: if name == "test" {
                vec![format!("{}#main", root.display())]
            } else {
                vec![]
            },
            ..SourceSet::default()
        });
    }
    Ok(model)
}
