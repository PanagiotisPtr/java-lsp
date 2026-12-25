use super::*;
#[test]
#[ignore = "uses the installed Gradle distribution in offline mode"]
fn gradle_source_sets() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("settings.gradle"),
        "rootProject.name='fixture'",
    )
    .unwrap();
    fs::write(root.path().join("build.gradle"),"plugins { id 'java' }\ndependencies { implementation files('one.jar'); testImplementation files('two.jar') }\ncompileJava { options.compilerArgs += ['--release','11'] }\ncompileTestJava { options.compilerArgs += ['--release','17'] }").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let rows = gradle(root.path(), temp.path(), true).unwrap();
    let deps = |kind: &str| {
        &rows
            .iter()
            .find(|set| set.roots.iter().any(|p| p.ends_with(kind)))
            .unwrap()
            .classpath
    };
    for row in &rows {
        assert_eq!(row.release, Some(if row.scope == "test" { 17 } else { 11 }));
    }
    assert!(deps("main/java").iter().any(|p| p.ends_with("one.jar")));
    assert!(!deps("main/java").iter().any(|p| p.ends_with("two.jar")));
    assert!(deps("test/java").iter().any(|p| p.ends_with("two.jar")));
}

#[test]
#[ignore = "uses mvn and Maven Central"]
fn maven_dependencies() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("pom.xml"),r#"<project>
      <modelVersion>4.0.0</modelVersion><groupId>example</groupId><artifactId>example</artifactId><version>1</version>
      <dependencies>
        <dependency><groupId>org.apache.commons</groupId><artifactId>commons-lang3</artifactId><version>3.14.0</version></dependency>
        <dependency><groupId>junit</groupId><artifactId>junit</artifactId><version>4.13.2</version><scope>test</scope></dependency>
      </dependencies>
    </project>"#).unwrap();
    let targets = load(root, Build::Maven, false).unwrap();
    assert!(
        targets[0]
            .libraries
            .contains("org.apache.commons.lang3.StringUtils")
    );
    assert!(!targets[0].libraries.contains("org.junit.Test"));
    assert!(targets[1].libraries.contains("org.junit.Test"));
    assert!(targets[1].libraries.contains("org.hamcrest.Matcher"));
}

fn sbt_fixture(build: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("project")).unwrap();
    fs::write(
        root.join("project/build.properties"),
        "sbt.version=1.10.7\n",
    )
    .unwrap();
    fs::write(root.join("build.sbt"), build).unwrap();
    tmp
}

#[test]
#[ignore = "uses sbt and Maven Central"]
fn sbt_dependencies() {
    let tmp = sbt_fixture(r#"scalaVersion := "2.13.16""#);
    let root = tmp.path();
    let targets = load(root, Build::Sbt, false).unwrap();
    for target in targets {
        assert!(target.libraries.contains("scala.Option"))
    }
}

#[test]
#[ignore = "uses mvn and Maven Central"]
fn maven_modules_are_isolated() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("pom.xml"),r#"<project><modelVersion>4.0.0</modelVersion><groupId>example</groupId><artifactId>parent</artifactId><version>1</version><packaging>pom</packaging><modules><module>one</module><module>two</module></modules></project>"#).unwrap();
    for (module, dep, version) in [
        ("one", "commons-lang3", "3.14.0"),
        ("two", "commons-text", "1.11.0"),
    ] {
        fs::create_dir(root.join(module)).unwrap();
        fs::write(root.join(module).join("pom.xml"),format!(r#"<project><modelVersion>4.0.0</modelVersion><parent><groupId>example</groupId><artifactId>parent</artifactId><version>1</version></parent><artifactId>{module}</artifactId><dependencies><dependency><groupId>org.apache.commons</groupId><artifactId>{dep}</artifactId><version>{version}</version></dependency></dependencies></project>"#)).unwrap();
    }
    let targets = load(root, Build::Maven, false).unwrap();
    assert_eq!(targets.len(), 4);
    for target in targets {
        assert_eq!(
            target
                .libraries
                .contains("org.apache.commons.text.WordUtils"),
            target.roots[0].contains("/two/")
        );
    }
}

#[test]
#[ignore = "uses Maven and Maven Central"]
fn reactor_links_sources_and_respects_release() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("pom.xml"),r#"<project><modelVersion>4.0.0</modelVersion><groupId>example</groupId><artifactId>parent</artifactId><version>1</version><packaging>pom</packaging>
      <modules><module>core</module><module>app</module></modules><properties><maven.compiler.release>17</maven.compiler.release></properties></project>"#).unwrap();
    let core = r#"<dependency><groupId>org.apache.commons</groupId><artifactId>commons-lang3</artifactId><version>3.14.0</version></dependency>"#;
    let app = r#"<dependency><groupId>example</groupId><artifactId>core</artifactId><version>1</version></dependency>
       <dependency><groupId>junit</groupId><artifactId>junit</artifactId><version>4.13.2</version><scope>test</scope></dependency>"#;
    for (name, deps) in [("core", core), ("app", app)] {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("src/main/java")).unwrap();
        fs::write(dir.join("pom.xml"),format!("<project><modelVersion>4.0.0</modelVersion><parent><groupId>example</groupId><artifactId>parent</artifactId><version>1</version></parent><artifactId>{name}</artifactId><dependencies>{deps}</dependencies></project>")).unwrap();
    }
    for offline in [false, true] {
        let targets = load(root, Build::Maven, offline).unwrap();
        assert_eq!(targets.len(), 4);
        let app = targets
            .iter()
            .find(|t| t.set.id == "example:app:1#main")
            .unwrap();
        assert_eq!(app.set.deps, ["example:core:1#main"]);
        assert!(
            app.libraries
                .contains("org.apache.commons.lang3.StringUtils")
        );
        assert!(!app.libraries.contains("org.junit.Test"));
        assert_eq!(app.libraries.release, 17);
        assert!(
            app.libraries
                .methods("java.util.List")
                .unwrap()
                .iter()
                .all(|m| m.name != "getFirst")
        );
        assert!(
            targets
                .iter()
                .find(|t| t.set.id == "example:app:1#test")
                .unwrap()
                .libraries
                .contains("org.junit.Test")
        );
        assert!(!root.join("core/target").exists())
    }
}

#[test]
#[ignore = "uses installed Gradle and Kotlin DSL"]
fn gradle_multimodule_and_generated_roots() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("settings.gradle.kts"),
        "rootProject.name=\"project\"\ninclude(\"one\", \"two\")",
    )
    .unwrap();
    for (name, deps) in [
        ("one", ""),
        ("two", "dependencies { implementation(project(\":one\")) }"),
    ] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("build.gradle.kts"),format!("plugins {{java}}\n{deps}\ntasks.withType<JavaCompile>().configureEach {{ options.release.set(17) }}\nsourceSets.main {{ java.srcDir(\"build/autogen\") }}")).unwrap();
    }
    let targets = load(root, Build::Gradle, true).unwrap();
    assert_eq!(targets.len(), 4);
    let get = |name: &str| {
        targets
            .iter()
            .find(|t| t.set.dir.ends_with(name) && t.set.scope == "main")
            .unwrap()
    };
    assert!(get("two").set.deps.contains(&get("one").set.id));
    assert!(!get("one").set.deps.contains(&get("two").set.id));
    assert_eq!(get("one").set.release, Some(17));
    assert!(
        get("two")
            .set
            .roots
            .iter()
            .any(|r| r.ends_with("build/autogen"))
    );
    assert!(!root.join("one/build/classes").exists())
}

#[test]
#[ignore = "uses sbt 1.10.7 on a fresh checkout"]
fn clean_bsp_without_descriptor() {
    let temp = sbt_fixture(
        r#"ThisBuild / scalaVersion := "2.13.16"
ThisBuild / javacOptions ++= Seq("--release", "11")
lazy val core = project
lazy val app = project.dependsOn(core).settings(Test / javacOptions := Seq("--release=17"))
lazy val root = (project in file(".")).aggregate(app,core)"#,
    );
    let root = temp.path();
    for module in ["app", "core"] {
        fs::create_dir_all(root.join(module).join("src/main/scala")).unwrap();
    }
    let model = crate::bsp::import(root, false).unwrap();
    let core = model
        .iter()
        .find(|t| t.roots.iter().any(|r| r.ends_with("core/src/main/scala")))
        .unwrap();
    let app = model
        .iter()
        .find(|t| t.roots.iter().any(|r| r.ends_with("app/src/main/scala")))
        .unwrap();
    assert_eq!(core.release, Some(11));
    assert_eq!(app.release, Some(11));
    let test = model
        .iter()
        .find(|t| t.dir.ends_with("app") && t.scope == "test")
        .unwrap();
    assert_eq!(test.release, Some(17));
    assert!(app.deps.contains(&core.id), "{:?} {}", app.deps, core.id)
}

#[test]
#[ignore = "uses sbt with a BSP connection file"]
fn actual_bsp() {
    let tmp = sbt_fixture(r#"scalaVersion := "2.13.16""#);
    let root = tmp.path();
    fs::create_dir(root.join(".bsp")).unwrap();
    fs::write(
        root.join(".bsp/sbt.json"),
        r#"{"name":"sbt","argv":["sbt","-bsp"]}"#,
    )
    .unwrap();
    let model = crate::bsp::import(root, false).unwrap();
    assert!(
        model
            .iter()
            .any(|set| set.roots.iter().any(|p| p.ends_with("main/scala"))
                && set.classpath.iter().any(|p| {
                    p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("scala-library")
                }))
    );
}
