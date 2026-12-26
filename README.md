# java-lsp

A standalone Rust language server for Java, with live Kotlin/JVM and Scala interoperability. Open a project, approve its build if you trust it, and start editing. The same process handles completion, navigation, diagnostics and refactoring across unsaved files in all three languages.

**Experimental.** Java is the primary language. The [milestone report](ROADMAP.md) and [compatibility notes](docs/COMPATIBILITY.md) describe the tested behavior and gaps, including known differences from IntelliJ IDEA.

## Getting started

Install a JDK with the APIs your project targets. The server discovers local JDKs. A newer JDK can supply an older API through `ct.sym`. The Rust executable performs language analysis in process. Build imports can launch the project's build tools and JVM.

### From source

Use Rustup and a C toolchain on Linux or macOS. The bundled HTTPS transport builds its TLS provider during compilation. The checkout pins the build toolchain in `rust-toolchain.toml`.

```sh
cargo build --release --locked
target/release/java-lsp --version
target/release/java-lsp --inspect . --class java.lang.String
```

Use the absolute path of `target/release/java-lsp` in your editor, or install with `cargo install --locked --path .`.

### From a local release archive

Choose the archive for your OS and CPU. The four targets are `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-unknown-linux-musl` and `x86_64-unknown-linux-musl`. The macOS binaries have ad hoc signatures. The packages are local builds.

```sh
# Run in the directory containing the archive and checksum.
archive=java-lsp-0.1.0-aarch64-apple-darwin.tar.gz
shasum -a 256 -c "$archive.sha256"     # or sha256sum -c
tar -xzf "$archive"
cd "${archive%.tar.gz}"
./install.sh
"$HOME/.local/bin/java-lsp" --version
```

The installer verifies and runs the candidate before replacing the executable. Set `PREFIX` to an absolute path to change the install prefix. `./install.sh --rollback` swaps the current executable with the last distinct installation in that prefix. Restart the editor's server after upgrading or rolling back.

## Editor setup

Use `java-lsp --stdio` as the command. Send a project root or workspace folders and attach Java, Kotlin and Scala buffers to one session. A client that forwards only Java sees Kotlin and Scala changes after they reach disk and the workspace refreshes. The server uses UTF-16 positions.

For Neovim, add the included adapter to your runtime path. In a source checkout, use the following in `init.lua`.

```lua
local root = vim.fn.expand("~/Projects/java-lsp")
vim.opt.runtimepath:prepend(root .. "/editors/neovim")
require("java_lsp").setup({ executable = root .. "/target/release/java-lsp" })
```

For an installed executable on `PATH`, point the runtime path at the extracted `editors/neovim` directory and call `require("java_lsp").setup()`. See the [Neovim guide](editors/neovim/README.md) for root detection, preview, undo, offline mode and trust commands.

## What happens on first open

1. The server indexes local source files, installed Java APIs and reusable project data. Unmanaged projects include JARs under `lib`, `libs` or `jars`, including nested versions. Sibling projects with different classpaths keep their source declarations and libraries separate. The server also reads Eclipse `.classpath` files, including those under `.jdtls`. Gradle, Eclipse and explicit classpaths support directories of compiled classes as well as JARs. It respects declared test-only libraries and test source roots, including custom directory names.
2. **Trust only projects whose code you are willing to run.** Build scripts, wrappers, plugins and BSP commands may execute arbitrary code and access the network. The server asks for a trust decision for each unknown root that has a build or refers to an external library or source attachment. A client that leaves the prompt unanswered stays in local mode.
3. For trusted projects, the server imports missing or stale build models in the background. It uses the build's compilation classpath for each source set. A dependency present only in tests or in an unrelated repository cache is insufficient for a production import.
4. Save build changes to trigger a refresh. If an import fails, editing continues using available local data and the previous model when reusable. Use the reload command to retry.

| Project | Automatic import |
| --- | --- |
| Gradle, Groovy or Kotlin DSL | Exports source sets, compiler settings, toolchains and ordered classpaths. Links outputs from included builds to live source sets on clean checkouts, including test fixtures. |
| Maven | Reads the effective model and dependency trees. Selects [JDK toolchains](https://maven.apache.org/guides/mini/guide-using-toolchains.html) separately for main and test code. Resolves external JARs and connects reactor modules through source dependencies. When Maven identifies missing artifacts, the server retries just the affected classpaths with those entries omitted. |
| sbt | Queries build targets, Java compiler options and classpaths over BSP using an existing descriptor or `sbt -bsp`. Falls back to exported compile and test classpaths. |

For [IntelliJ projects](https://www.jetbrains.com/help/idea/creating-and-managing-modules.html) without a build, the server reads `.idea/modules.xml`, `.iml` files and project libraries. It keeps main and test code separate and follows exported module dependencies. An IDE installation is optional.

A folder with [VS Code Java settings](https://code.visualstudio.com/docs/java/java-project#_manage-dependencies-for-unmanaged-folder) can open directly in other clients. The server reads `.vscode/settings.json` for library patterns, exclusions, source attachments, source and output directories and the default Java release. A build model or explicit server classpath takes precedence.

For a multi-project Eclipse checkout, open the common workspace folder. The server follows [project dependencies and exports](https://help.eclipse.org/latest/topic/org.eclipse.jdt.doc.isv/reference/api/org/eclipse/jdt/core/IClasspathEntry.html) by `.project` name, even if a directory has a different name. It reads source filters, compiler levels and test scopes. Libraries can attach source JARs, ZIPs or unpacked source directories. Trusted projects can use absolute paths, linked resources and the `M2_REPO`, `GRADLE_USER_HOME` and `IVY_HOME` classpath variables.

Build roots can be nested. Trusted Maven reactors and Gradle composite builds can also link live sources in a sibling checkout. When several tools describe the same directory, discovery favors Gradle, then Maven, then sbt. Online imports prefer local wrappers. Offline imports can use a cached wrapper distribution without running the bootstrap script. When a distribution is unavailable, the server checks `GRADLE_HOME`, `MAVEN_HOME` or `SBT_HOME` and then `PATH`. Existing repository, proxy and credential settings stay with the build tool. On the first go-to-definition, the server looks for matching source archives. Trusted online projects can fetch sources automatically, including for unmanaged JARs. Keep following definitions inside read-only Java, Kotlin and Scala sources with the original module’s dependency versions. See [dependency navigation](docs/PROTOCOL.md#dependency-navigation) for cache locations, trust and fallback behavior.

Most projects need no configuration file. Local analysis recognizes Java pins from jenv, SDKMAN, asdf and mise. The server looks in configured JDK homes, on `PATH` and in standard system and version-manager directories. See [client options and requests](docs/PROTOCOL.md) for explicit classpaths, language versions, trust and offline behavior. Offline mode requests local dependency resolution. It cannot stop build scripts from using the network.

## Daily editing

- Complete packages, imports, types, constructors, members, generics and selected stream conversions. Java completion ranks compatible values first in return statements, assignments, arguments, conditions and lambdas. Inspect signatures, documentation, semantic tokens and inlay hints.
- Select Java [live and postfix templates](docs/PROTOCOL.md) such as `psvm`, `sout`, `ready.if`, `items.for` and `value.var` in a snippet-capable client.
- Navigate to declarations, implementations, references, type and call hierarchies, workspace symbols and dependency sources.
- Check Java errors, flow warnings and resource usage. Format Java code, add missing imports or organize imports with checks for symbol collisions and Javadoc links. In Neovim, use `:JavaLspAddMissingImports` or `:JavaLspOrganizeImports` to preview the changes.
- Request a quick fix at an error to import or qualify a static member, create missing types, members, parameters or locals from usage, handle checked exceptions, convert a value or repair a missing return. The server checks proposed repairs against a temporary revision before returning edits.
- Use Java code actions to switch between a forwarding lambda and a method reference, including calls inside stream and Spark pipelines.
- Rename across languages, move files, change signatures, extract interfaces and turn selected Java expressions into parameters, local variables, constants or methods. Inline selected Java declarations and generate common members. The server returns edits for the client to review. Keep a clean working tree before broad refactorings.
- Resolve common Lombok-generated members and inspect candidate Spring beans. Dynamic framework behavior has [known limits](docs/COMPATIBILITY.md).

## Troubleshooting

- **Missing dependency.** Check the workspace root, trust decision, build logs and offline state. Request `javaLsp/projectModel` with the file URI and qualified class name to see which target and archive the server selected. See `unresolved` for missing Maven or Gradle dependencies and local JARs. Retry with `javaLsp.reload`.
- **Wrong Java API.** Check the target release and JDK home in the model. To inspect just the local filesystem, run `java-lsp --inspect ROOT [JAR_OR_DIRECTORY ...] [--release N] [--jdk PATH] [--class QUALIFIED_NAME]`. This command never evaluates the build.
- **Old results.** Check that every open buffer uses the same server. If necessary, stop the server and move its rebuildable cache aside. It lives under `$XDG_CACHE_HOME/java-lsp` or `~/.cache/java-lsp`. It includes local source text, archive indexes, build models and extracted sources. Unsaved buffers stay in memory.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release
cargo build --locked --release
nvim --headless -i NONE -u NONE -l tests/tools/neovim.lua
python3 tests/tools/bench.py
```

The [test guide](tests/README.md) covers external tools, compiler comparisons, offline imports and the larger workload. See [benchmark results](docs/BENCHMARKS.md) for the machines, latency distributions and memory use.
