//! Use the trusted build resolver for managed dependencies and first-party
//! repository metadata for unmanaged JARs. All network I/O runs off the LSP loop.
mod artifact;
mod central;
use super::*;
use artifact::Artifact;
pub use artifact::local;

pub fn coordinates(path: &Path) -> Option<String> {
    Some(Artifact::identify(path)?.id())
}

const GRADLE: &str = r#"
gradle.projectsEvaluated {
    gradle.rootProject.tasks.register('javaLspSources') {
        doLast {
            def dir = new File(System.getProperty("javaLsp.module")).canonicalFile
            def module = gradle.rootProject.allprojects.find { it.projectDir.canonicalFile == dir }
            def artifact = System.getProperty("javaLsp.artifact") + ":sources@jar"
            def dep = module.dependencies.create(artifact)
            module.configurations.detachedConfiguration(dep).resolve()
        }
    }
}
"#;

pub fn fetch(target: Option<&Target>, archive: &Path) -> Result<()> {
    let (Some(target), Some(id)) = (target, Artifact::repository(archive)) else {
        return central::fetch(archive);
    };
    if !target.set.classpath.iter().any(|p| p == archive) {
        return Err("Outside selected classpath".into());
    }
    let id = id.id();
    let root = &target.root;
    match target.build {
        Build::Maven => run(Build::Maven
            .tool(root, false)
            .args([
                "-B",
                "-ntp",
                "-N",
                "-q",
                "org.apache.maven.plugins:maven-dependency-plugin:3.7.0:get",
                "-Dtransitive=false",
            ])
            .arg(format!("-Dartifact={id}:jar:sources")))?,
        Build::Gradle => {
            let dir = tempfile::tempdir()?;
            let script = dir.path().join("sources.gradle");
            fs::write(&script, GRADLE)?;
            // An included project has its own repositories, but the
            // composite's wrapper still selects the Gradle distribution.
            run(Build::Gradle
                .tool(root, false)
                .current_dir(target.set.build_root.as_ref().unwrap_or(root))
                .args(["-q", "--no-configuration-cache", "--init-script"])
                .arg(script)
                .arg(format!("-DjavaLsp.module={}", target.set.dir.display()))
                .arg(format!("-DjavaLsp.artifact={id}"))
                .arg(":javaLspSources"))?
        }
        Build::Sbt => crate::bsp::sources(root, &target.set.id)?,
    }
    if local(archive).is_empty() {
        return Err("No matching source archive".into());
    }
    Ok(())
}

#[test]
fn accepts_only_named_repository_artifacts() {
    for p in [
        "/tmp/repository/a/b/lib/1.2/lib-1.2.jar",
        "/external/files-2.1/a.b/lib/1.2/hash/lib-1.2.jar",
        "/host/maven2/a/b/lib/1.2/lib-1.2.jar",
    ] {
        assert_eq!(coordinates(Path::new(p)).as_deref(), Some("a.b:lib:1.2"))
    }
    assert!(coordinates(Path::new("/work/lib/app.jar")).is_none());
}
