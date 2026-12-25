use super::*;
// Export only the evaluated inputs, using the existing toolchain selection
// and dependency resolution. Never invoke a compiler task during Gradle sync.
const GRADLE: &str = r#"
gradle.projectsEvaluated {
    def root = gradle.rootProject
    root.tasks.register('javaLspExportModel') {
        doLast {
            def model = []
            root.allprojects.each { module ->
                module.extensions.findByName('sourceSets')?.each { s ->
                    def compile = module.tasks.findByName(s.compileJavaTaskName)
                    def release = compile?.options?.release?.orNull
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
                    def cp = (compile?.classpath ?: s.compileClasspath).files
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
                    model.add([dir:module.projectDir.absolutePath, scope:s.name,
                        roots:paths(s.allSource.srcDirs), generated:paths(generated), outputs:paths(classes),
                        classpath:paths(cp), jdk:home, release:release ?: (target?.isInteger()?target.toInteger():null),
                        preview:compile?.options?.compilerArgs?.contains('--enable-preview') ?: false,
                        scala:scala?.name?.tokenize('-')?.last()?.minus('.jar'),
                        kotlin:kotlin, kotlinModule:kotlinModule, kotlinFlags:kotlinFlags])
                }
            }
            new File(System.getProperty('javaLsp.model')).text = groovy.json.JsonOutput.toJson(model)
        }
    }
}
"#;

pub(super) fn gradle(root: &Path, tmp: &Path, offline: bool) -> Result<Model> {
    let script = tmp.join("model.gradle");
    let output = tmp.join("model.json");
    fs::write(&script, GRADLE)?;
    let mut cmd = tool(root, "gradle", "gradlew", offline);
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
    Ok(serde_json::from_slice(&fs::read(output)?)?)
}
