use super::*;
// Export only the evaluated inputs, using the existing toolchain selection
// and dependency resolution. Never invoke a compiler task during Gradle sync.
const GRADLE: &str = r#"
gradle.projectsEvaluated {
    def root = gradle.rootProject
    root.tasks.register('javaLspExportModel') {
        // An included project may export only a future classes directory on
        // a clean checkout. Export its source model using this same wrapper.
        dependsOn gradle.includedBuilds.collect { it.task(':javaLspExportModel') }
        doLast {
            def model = []
            root.allprojects.each { module ->
                module.extensions.findByName('sourceSets')?.each { s ->
                    def compile = module.tasks.findByName(s.compileJavaTaskName)
                    def release = compile?.options?.release?.orNull
                    def args = compile?.options?.compilerArgs ?: []
                    def flag = args.lastIndexOf('--release')
                    if (release == null && flag >= 0 && args.size() > flag + 1 && args[flag+1].isInteger())
                        release = args[flag+1].toInteger()
                    def home = null
                    try { home = compile?.javaCompiler?.orNull?.metadata?.installationPath?.asFile?.absolutePath }
                    catch (Exception ignored) {}
                    def target = compile?.targetCompatibility?.replaceFirst('^1[.]', '')
                    def generated = [
                        compile?.options?.generatedSourceOutputDirectory?.orNull?.asFile,
                        module.file("build/generated/ksp/$s.name/java"),
                        module.file("build/generated/ksp/$s.name/kotlin"),
                        module.file("build/generated/source/kapt/$s.name")
                    ].findAll { it != null }
                    def classes = s.output.classesDirs.files.toList()
                    def jar = module.tasks.findByName(s.jarTaskName)
                    if (jar instanceof org.gradle.jvm.tasks.Jar) classes.add(jar.archiveFile.get().asFile)
                    def cp
                    def missing = []
                    try {
                        cp = (compile == null ? s.compileClasspath : compile.classpath).files
                    } catch (org.gradle.api.artifacts.ResolveException ignored) {
                        // One unavailable dependency should not hide working
                        // dependencies or discard every other source set.
                        def config = module.configurations.getByName(s.compileClasspathConfigurationName)
                        cp = config.incoming.artifactView { lenient(true) }.files.files
                        if (s.name == 'test') cp = module.sourceSets.main.output.files + cp
                        missing = config.incoming.resolutionResult.allDependencies.findAll {
                            it instanceof org.gradle.api.artifacts.result.UnresolvedDependencyResult
                        }.collect { it.attempted }.findAll {
                            it instanceof org.gradle.api.artifacts.component.ModuleComponentSelector &&
                                it.displayName ==~ /[A-Za-z0-9._+-]+:[A-Za-z0-9._+-]+:[A-Za-z0-9._+-]+/
                        }.collect { it.displayName }.unique()
                        if (!missing) missing = [config.name]
                    }
                    // File-based Maven repositories can live outside the
                    // Gradle cache. Keep module IDs distinct from loose files.
                    def artifacts = [:]
                    if (cp.any { it.name.endsWith('.jar') && !it.path.contains('/files-2.1/') }) {
                        def config = module.configurations.getByName(s.compileClasspathConfigurationName)
                        def resolved = config.incoming.artifactView { lenient(true) }.artifacts
                        resolved.artifacts.each { entry ->
                            def id = entry.id.componentIdentifier
                            if (id instanceof org.gradle.api.artifacts.component.ModuleComponentIdentifier && cp.contains(entry.file))
                                artifacts[entry.file.absolutePath] = id.displayName
                        }
                    }
                    def scala = cp.find { it.name.startsWith("scala3-library_") } ?: cp.find { it.name.startsWith("scala-library-") }
                    def kotlin = cp.find { it.name ==~ /kotlin-stdlib-[0-9].*[.]jar/ }?.name?.minus('kotlin-stdlib-')?.minus('.jar')
                    def kotlinFlags = []
                    def kotlinModule = null
                    try {
                        def task = module.tasks.findByName(s.getCompileTaskName("kotlin"))
                        kotlin = task?.compilerOptions?.languageVersion?.orNull?.version ?: kotlin
                        kotlinFlags = task?.compilerOptions?.freeCompilerArgs?.orNull?.findAll {
                            it in ['-Xcontext-parameters','-Xwhen-guards','-Xmulti-dollar-interpolation','-Xexplicit-backing-fields']
                        } ?: []
                        kotlinModule = task?.compilerOptions?.moduleName?.orNull
                    } catch (Exception ignored) {}
                    def paths = { files -> files.collect { it.absolutePath } }
                    model.add([dir:module.projectDir.absolutePath, buildRoot:root.projectDir.absolutePath, scope:s.name,
                        roots:paths((s.allSource.srcDirs - s.resources.srcDirs) + s.java.srcDirs), generated:paths(generated), outputs:paths(classes),
                        classpath:paths(cp), artifacts:artifacts, unresolved:missing, jdk:home, release:release ?: (target?.isInteger()?target.toInteger():null),
                        preview:args.contains('--enable-preview'),
                        scala:scala?.name?.tokenize('-')?.last()?.minus('.jar'),
                        kotlin:kotlin, kotlinModule:kotlinModule, kotlinFlags:kotlinFlags])
                }
            }
            def base = new File(System.getProperty('javaLsp.model'))
            def dest = gradle.parent == null ? base : File.createTempFile("included-", ".json", base.parentFile)
            dest.setText(groovy.json.JsonOutput.toJson(model), 'UTF-8')
        }
    }
}
"#;

pub(super) fn gradle(root: &Path, tmp: &Path, offline: bool) -> Result<Model> {
    let script = tmp.join("model.gradle");
    let output = tmp.join("model.json");
    fs::write(&script, GRADLE)?;
    let mut cmd = Build::Gradle.tool(root, offline);
    if offline {
        cmd.args([
            "--offline",
            "-Dorg.gradle.java.installations.auto-download=false",
        ]);
    }
    run(cmd
        .args(["-q", "--no-configuration-cache", "--init-script"])
        .arg(script)
        .arg(format!("-DjavaLsp.model={}", output.display()))
        .arg(":javaLspExportModel"))?;
    let mut model: Model = serde_json::from_slice(&fs::read(output)?)?;
    let mut included = vec![];
    for file in tmp.read_dir()? {
        let file = file?;
        if file
            .file_name()
            .to_str()
            .is_some_and(|s| s.starts_with("included-") && s.ends_with(".json"))
        {
            included.extend(serde_json::from_slice::<Model>(&fs::read(file.path())?)?);
        }
    }
    included.sort_by(|a, b| (&a.dir, &a.scope).cmp(&(&b.dir, &b.scope)));
    model.extend(included);
    for set in &mut model {
        set.artifacts.retain(|p, id| download::needs_mapping(p, id));
    }
    Ok(model)
}
