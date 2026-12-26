# Verification guide

Run these commands from a **source checkout**. Use Rustup with the pinned toolchain. The default tests run over local fixtures and launch the actual server using framed stdio. Additional tests use Python 3.11+, JDKs, compilers and build tools. Use a disposable workspace for trusted imports. Build scripts, plugins and BSP descriptors can run project code. Fixture preparation downloads dependencies. Allow several GiB for test artifacts.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release
cargo build --locked --release
```

Set `JAVA_HOME` to a JDK 21 directory with sources and put its `bin` first on `PATH` unless noted otherwise. Use a JDK 17 home for Spark and a JDK 25 home for the release sweep. Set `JDK17` and `JDK25` to those directories. Maven, Gradle and sbt must be on `PATH` for their respective tests.

## Fixture setup

```sh
python3 tests/tools/fixtures.py
python3 tests/tools/fixtures.py sources
python3 tests/tools/mixed.py build
```

Versions are pinned in `tests/tools/fixtures.py`. It writes compiler paths under `target/matrix` and uses its own Maven repository. The `mixed.py` step builds and verifies the compiler-generated libraries. In tests only, compilers generate the expected results or validate transformed programs. The server answers requests in Rust.

## Build and editor integration

The stdio test `completion_documentation_follows_overrides_and_live_edits` checks overloads, inheritance, comment formatting and document versions. `archives.py` checks documentation and definitions against multi-release source JARs. The headless Spark test resolves an inherited Scala comment from a Java completion and a hover.

The stdio navigation tests open files through both spellings of a linked directory, reload, check push and pull diagnostics, exercise legacy and versioned edits, and try a duplicate open. A temporary wrapper records whether switching the workspace link transferred trust. The Neovim suite checks a physical buffer in a symlinked workspace through a public class rename and undo.

The stdio suite opens 120 Java documents, requests diagnostics for all of them and requests an import edit before receiving any replies. It checks every response and the refresh notifications. A second test closes an unsaved dependency and verifies that the editor is prompted to update the remaining caller's diagnostics.

The insert-mode test opens Neovim's built-in completion menu, selects Java methods and constructors and verifies the edited buffer, arguments, imports, cursor placement and cancellation. The unfinished-file cases accept a switch label, annotation argument, imported enum or local while leaving missing delimiters untouched. The stdio tests also check that resolving a completion preserves live diagnostics, document symbols and UTF-16 offsets. The headless Neovim test also selects type and parameter creation through `vim.lsp.buf.code_action`. It checks cancellation, document changes, a destination created during preview, navigation to the new class, grouped undo and refusal to delete a modified file.

Run individual optional tests with `cargo test --release NAME -- --ignored`. For example, `gradle_` tests generated sources and source-set classpaths. `reactor_links_sources` exercises a clean Maven reactor. `clean_bsp_without_descriptor` runs sbt discovery. `automatic_maven_source_download` checks source lookup from a fresh repository.

With the fixtures prepared, run the full suite without setting project paths.

```sh
cargo test --locked --release -- --include-ignored
python3 tests/tools/discovery.py
python3 tests/tools/idea_modules.py --run
python3 tests/tools/eclipse.py --run
python3 tests/tools/maven_builds.py
python3 tests/tools/maven_builds.py --offline
python3 tests/tools/maven_toolchains.py
python3 tests/tools/maven_toolchains.py --offline
python3 tests/tools/managed_sources.py
python3 tests/tools/sbt_builds.py
python3 tests/tools/sbt_builds.py --offline
python3 tests/tools/kotlin_builds.py
python3 tests/tools/kotlin_builds.py --offline
nvim --headless -i NONE -u NONE -l tests/tools/neovim.lua
nvim --headless -i NONE -u NONE -c 'luafile tests/tools/complete.lua'
python3 tests/tools/navigation.py
python3 tests/tools/dependency_paths.py
```

`archives.py` checks the winning archive against `javac`, verifies competing binaries in classpath order and adds and removes two live declarations of the same Java class. It compiles constructor suggestions from a separate package with both cold and cached class headers, including generic bounds and an indirect implementation. The headless Neovim suite checks `:JavaLspExplain` against a Spark method, a platform type and a missing class.

`idea_modules.py` replays the 204 type references in `tests/idea/editor/modules.tsv` from 12 modules, nine compiled libraries and six Java source files. It checks definitions, source attachments, exclusions, test access, an exported dependency change and recovery from a missing JAR. With `--run` it compiles and executes the unsaved Java, Kotlin and Scala sources before and after a cross-module rename. To verify the stored observations independently, use `python3 tests/tools/idea_modules.py --idea /path/to/idea` with the pinned IDE described below.

`eclipse.py` checks 448 lookups and definitions against `tests/compiler/eclipse.tsv`. Each row lists the types accepted by the Eclipse Java builder in a probe file. The fixture has 12 projects, exported and private dependencies, separate test outputs, source filters and two paths with different test visibility. The live test changes descriptors and compiler preferences while Java, Kotlin and Scala buffers remain open. With JDK 21, add `--jdtls /path/to/distribution` to repeat the reference build using the plugins from Eclipse JDT LS 1.54.0 in a disposable copy. The test starts its own Equinox application without the language server.

`discovery.py` checks three sibling projects with same-named Java classes, different local JAR APIs and separate version pins. The VS Code Java fixture changes settings and external libraries in place, checks glob ordering and exclusions, opens an unsaved source root and resolves a custom source archive. It verifies build and explicit classpath precedence, output filtering, trust revocation and symlink protection. The headless Neovim workflow opens a checkout with spaces, brackets and Unicode in its name. An Eclipse workspace checks a custom test source directory before it exists on disk, a missing test library and a local source attachment. A second project covers a Maven classpath variable, a linked directory, an absolute JAR, changes of trust, replacement of an external JAR, fresh source positions and an attempted symlink escape. A compiled directory case checks an explicit classpath, an Eclipse attachment, Gradle import, nested classes, generic signatures and removal and recreation during a clean build. The script also uses the installed Gradle offline. It imports a clean three-build composite with separate releases, test fixtures and a custom source root. It tests navigation and a live producer edit, restarts from cache, breaks the included build and then recovers with a changed Java release. A sibling checkout tests trust on cached imports, source navigation, build and source edits outside the workspace, a source directory created after import and dependency removal. A separate case checks production diagnostics and test navigation when test artifacts are missing, automatic recovery using a local Maven repository and isolation from a broken nested build.

To repeat the completion stress test on another project, set `SPARK_PROJECT` to the absolute path of an unmanaged workspace with Spark SQL dependencies in `lib` or `.classpath`. Otherwise it uses the pinned Spark 4 classpath. Neovim runs without a user configuration. Its test includes Spark when those dependencies are present.

For `maven_toolchains.py`, set `JDK11`, `JDK17` and `JDK25` to those JDK homes and run Maven with `JAVA_HOME` on JDK 21. Run the online test first to cache the plugins. The eight projects compare the model with Maven’s compiler logs, generated class versions and two expected failures. They cover user and global toolchains, per-execution overrides, runtime and installed JDK selection, a Java 11 API diagnostic in an unsaved file, atomic replacement of an external configuration file, trust and cache invalidation.

`maven_builds.py` compares a clean quiet reactor with real Maven compilation. It checks a profile switch, custom and extra source roots, independent test releases, a runtime JAR and a dependency on a sibling’s test JAR. It uses an isolated Maven repository under `target/matrix/repo` and checks recovery after a missing test dependency appears. Run it online once to populate the plugin cache before the offline pass.

`sbt_builds.py` imports a clean Java and Scala build with a custom source root and separate Java 11 and 17 compilation settings. It checks a live Scala edit from Java and a cached restart with the BSP descriptor generated by sbt. It compares class file versions and a rejected API call with sbt compilation. Run it online before the offline pass to cache Scala 2.13.16.

`managed_sources.py` uses the prepared Maven plugins, Gradle and a local repository with generated JARs that lack Maven metadata. It tests a module-specific repository, a custom cache, a file repository and an HTTP server bound to loopback. Production and test navigation must select the correct read-only source on the first request and after restarting offline.

The wrapper cache regression uses directory names from Gradle 9.7.1 and both Maven Wrapper 3.3.4 layouts for Maven 3.9.9. To exercise a real offline installation, populate the distribution and plugin caches online first, then restart a trusted workspace offline with a fresh server cache and no build tools on `PATH`. Check `javaLsp/projectModel` for resolved targets.

The opt-in navigation test requires a JDK 17 or newer, Gradle and Maven Central. It uses a clean Neovim session and temporary project and cache directories. Each case presses `gd` once and verifies the visited filename, language, cursor, permissions and client count. It covers an offline Gradle dependency through the first trust decision, unmanaged Spark 4.2.1, Commons Lang 3.17.0, a renamed Kotlin 2.4.0 JAR, overloads, offline restarts, disabled downloads, cache corruption, linked and embedded sources, and readable fallbacks. The Spark chain goes from `JavaPairRDD.partitionBy` through `Partitioner`, `RDD`, `SparkContext`, `SparkConf` and `Logging` to SLF4J’s `Logger` and `Marker`. Use `--proof /path/to/Proof.java` to also check an existing Spark 4.2.1 project with the matching `FailureTests.java`. Set `NVIM_BIN` to select Neovim and `JAVA_LSP` to select the server.

`dependency_paths.py` uses the prepared Kotlin 2.4.0 and Scala 2.13.18 compiler fixtures. It compiles and executes both overloads across four library JARs, checks the exact source line and token at each jump in Neovim, and repeats offline. Two modules share the same entry points but use incompatible leaf libraries. The stdio test closes the original callers, changes the module classpath, checks both versions and replaces a binary in place to test stale source rejection.

## Java compiler and IDE comparisons

```sh
python3 tests/tools/releases.py --home "$JDK25" --releases 8-25
python3 tests/tools/bindings.py --home "$JDK25" --releases 8-25 --full
python3 tests/tools/archives.py
JAVA_HOME="$JDK25" python3 tests/tools/modules.py
python3 tests/tools/transform.py 8 11 17 21
python3 tests/tools/functions.py 8 11 17 21
python3 tests/tools/parameters.py 8 11 17 21
python3 tests/tools/imports.py 8 11 17 21
python3 tests/tools/patterns.py 16 17 21
python3 tests/tools/doc_links.py
python3 tests/tools/doc_links.py --commons
python3 tests/tools/javadoc.py --home "$JDK25" 11 17 21 23 25
python3 tests/tools/idea.py
python3 tests/tools/editor.py
python3 tests/tools/values.py 8 11 17 21
python3 tests/tools/templates.py 8 11 17 21
python3 tests/tools/lombok.py --all
python3 tests/tools/spring.py
```

`doc_links.py` uses JDK 21 `DocTrees` to compare declaration positions for source links and binary owners, names and erased signatures for library links. Use `--commons` with the pinned Commons Lang checkout. When the Javadoc omits an overloaded method's parameters, the server must offer the compiler's choice and withhold automatic rename. `archives.py` also compiles three overloads with the same type variable name and checks signature help and navigation in live source and from a JAR.

`javadoc.py` follows parameter tags back to declarations and checks hover, references and signature help after live renames and reordering. It also starts a rename and a signature change from a second file, moves and drops linked descriptions and retains the label on a renamed link. Both revisions must compile and pass `javadoc -Xdoclint:all -Werror`. From Java 23 it repeats the checks with Markdown comments.

`modules.py` needs JDK 25 with `lib/src.zip`. It uses isolated offline projects and checks module and class navigation, the selected method overload, transitive readability, qualified exports and unsaved descriptor changes. It compiles and executes the same program with source modules and with modular JARs. The compact-file case compiles and runs before and after organizing imports and renaming members. Negative cases include ambiguous imports and release 21 guards. The same test applies repairs for missing module dependencies, verifies document versions, runs the changed programs and exercises qualified exports and transitive dependencies.

`patterns.py` takes target releases and checks each pattern-variable fix alone and together. Run it with JDK 25 for releases 16 through 25. With the production sources and classpath below, `python3 tests/tools/patterns.py --projects` on JDK 21 also compiles Commons Lang for Java 21 and Spring Core for Java 17. Where pattern matching changes branch instructions, the test compares the ordered symbolic operands reported by `javap`.

`imports.py` compares 80 Java files with the IntelliJ results in `imports.tsv`. It checks repeatability, compiles the original and changed sources without debug offsets, compares every class file, runs the methods and checks documentation links with `javadoc`. With JDK 25 on `PATH` and in `JAVA_HOME` add `25` to the release list. Reproduce the observations with `--idea "$IDEA_HOME"` in the isolated IDE environment described below.

`parameters.py` checks the 12 Extract Parameter examples in `Parameters.java` and their caller against `parameters.tsv`. Use `--idea /path/to/idea` to rerun the processor in the pinned IDE. Add `--delegate` to verify `parameter-delegates.tsv` with Generate delegate enabled. The normal run compiles and executes the original, every single edit and their combination in both modes. It checks the ambiguous varargs case separately with `javac`, nine evaluation and reference cases in `ParameterEffects.java`, stale versions, 28 refusals and a client compiled before and after the API changed. With JDK 25, include `25` in the release list. The compiled `refactors.py --all` matrix also checks literal values and unchanged calls to a forwarding method across Java, Kotlin and Scala callers.

`functions.py` compares Java lambda and method reference rewrites with the two IntelliJ inspections recorded in `functions.tsv`. It compiles each accepted edit in isolation, the original program and a combined edit, runs assertions on each, and checks the unsaved changes and undo. `spark.py --run` applies both directions to a mixed-language job and executes the original and revised RDD operations in one Spark session.

`transform.py` applies edits to Java buffers, compiles the original and modified classes side by side and checks the observable results. Generation cases exercise default interfaces, generic method bounds, varargs, checked exceptions, delegation and overload preservation. The headless Neovim suite previews, applies and undoes member generation and inlining.

`lombok.py` compares each Java call in the fixture to its compiled owner, name and JVM descriptor. It checks generated navigation, ten linked renames, rejected collisions and annotation changes in unsaved buffers. The independent build invokes the pinned Lombok processor outside the server, runs Java assertions and compiles and runs Kotlin and Scala clients. Use `--edit-only` to exercise the editor path alone.

`spring.py` compares unsaved bean targets, qualifier completion, aliases, collection injection and typed context lookups against an isolated Spring application started by the test. Rerun `python3 tests/tools/fixtures.py spring` when upgrading an existing test cache to include Jakarta annotations.

For a specific native JDK, pass `--home /absolute/jdk` to `releases.py` and `bindings.py` without `--releases`. The former compares Java-visible platform methods. The latter compares types, descriptors, overloads, declarations and diagnostics at specific positions. Use the actual JDK, including its platform files. The `--release` sweep on JDK 25 and the per-JDK runs answer different questions.

`values.py` checks enum constants and annotation attributes against IntelliJ and compiles every insertion. In `Completion.java`, `/*^...*/` records Basic Completion for enum constants, `/*!...*/` records Smart Completion for constants, and `/*+...*/` records annotation attributes. The probe compares constant names before adding qualifiers. The test runs the edited switches and requires a duplicate-label error for every excluded constant. JDK 25 can also target release 25.

`editor.py` compares the first group of Java suggestions with Smart Completion in the pinned IDEA build. Entries marked `/*~...*/` in `Completion.java` use the SMART request. The script applies each promoted result to the expression, expands argument placeholders and compiles complete classes with `javac --release 21`. This includes method and constructor references, primitive and boxed receivers, checked exceptions and ambiguous calls. Bare method references have a marker immediately after `::`. Separate probes check the compiler errors for six incompatible values, 17 incompatible choices after explicit type arguments and 18 methods incompatible with a comparator bound or a later `orElse` call. Basic completion observations use `/*?...*/` and continue to compare all prefix-matching labels. Class body markers `/*%...*/` also inspect alternate method lookup strings and the rendered signature. The test compiles all suggested declarations and calls the generated methods, including overrides that forward to a superclass or interface default.

`templates.py` compares template availability in `Templates.java` against the Java postfix provider and live template manager in the same IDE build. It applies the primary edit, additional edits and tab stops, compiles all 52 shortcuts and runs evaluation, loop and resource checks. The insert-mode test checks acceptance and cancellation with real snippet fields on Neovim 0.10–0.13.

`editor.py` applies completion edits for inherited, shadowed, nested and local classes. The test compiles the chosen constructors and checks the resulting class identities at runtime. It also runs `tests/tools/repairs.py`. It isolates errors from `tests/idea/editor/Repairs.java`, requests fixes over stdio, applies the versioned edits in memory and checks the resulting files with JDK 21. `repairs.tsv` contains the IDE's registered actions, including options that leave an isolated example invalid. The test records the exceptions and checks each alternative in the static import chooser. Type creation tests also apply the generated sibling file in an isolated directory. The script compiles fixes across five Java releases and checks evaluation order, single evaluation of switch selectors, sealed subclasses, type conversions and branch behavior. Rust integration tests exercise rejected changes to methods and constructors with unsaved callers.

The IDE replays compare the server with checked-in results in `tests/idea`. Each enabled inspection in `Profile.xml` has a positive example. The replay compares file, code, severity and UTF-16 range and checks the named exceptions. `Run.java` exercises behavior before and after the preferred edits, including array contents, optional values and output from a modified string. To regenerate independently on Linux, pass `--idea /path/to/idea` to each of `idea.py` and `editor.py`. Each creates a new IDE configuration. Use the [pinned build and profile](../docs/COMPATIBILITY.md) and a JDK 21. An optional `--work` path retains the raw results in a new directory. Review differences against compiler behavior before changing expected outcomes.

`loops.py` exercises the original, every accepted edit and the combined edit using `LoopChecks.java`. It checks overloads, raw casts, side effects, early exits and custom lists. Use `--projects` on JDK 21 to compile Spring Core and exercise its CGLIB classes before and after the edits. Only the test JVM for that library opens `java.lang` to CGLIB. With JDK 25, use `8 11 17 21 25` without `--projects` for all five target releases.

`sequences.py` checks that Java 8 through 20 fixtures keep their original calls. It runs each Java 21 collection fix individually and together, checking iteration order, exact exception types, aliases, side effects and overrides. On JDK 25, pass `21 22 23 24 25` to check every supported release with sequenced collections. The optional `--projects` flag uses the production fixtures to run Commons Lang and Spring Core APIs before and after the applicable collection edits.

`boxing.py` runs the original, every accepted fix in isolation and the combined change with `BoxingChecks.java`. It checks overloads, null exceptions, numeric limits, precedence, Boolean short-circuiting, comments and list removal. Run with JDK 25 and append `25` to the release list to check that API level. Neovim exercises both preferred fixes and ordinary undo.

For production inspection comparisons, use JDK 21 for both the server and the IDE. The compiler replays separately use Java 8 for Commons Lang and Java 17 for Spring.

```sh
python3 tests/tools/corpus.py --fetch --inspect commons-lang spring-framework
python3 tests/tools/fixtures.py annotations
python3 tests/tools/spring_corpus.py --build --prepare-only core
python3 tests/tools/idea.py --commons
python3 tests/tools/idea.py --commons --annotations 13.0
python3 tests/tools/idea.py --commons --annotations 23.0.0
python3 tests/tools/idea.py --spring-core
python3 tests/tools/sequences.py --projects
python3 tests/tools/loops.py --projects
python3 tests/tools/boxing.py 8 11 17 21
python3 tests/tools/idea.py --commons --identical UnnecessaryBoxing
python3 tests/tools/idea.py --commons --identical UnnecessaryUnboxing
python3 tests/tools/idea.py --spring-core --identical UnnecessaryUnboxing
python3 tests/tools/idea.py --commons --identical MissingSerialAnnotation
python3 tests/tools/idea.py --spring-core --identical MissingSerialAnnotation
```

The `--identical` checks isolate the serialization fixes and compare all class files built with `-g:none` before and after the edit. The sample also checks the stream identifiers and restores a serialized object.

The scripts verify source digests, apply preferred edits in temporary copies, recheck changed buffers and compile the whole source set with annotation processing disabled. The original source files are untouched. The default comparison checks all expected differences. Add `--strict` to fail on any discrepancy. To verify the stored reference against an independent IDE run, add `--idea /path/to/idea` to any `idea.py` command.

Use the same pinned projects, JDK 21 and IntelliJ installation for production import comparisons. The IDE command records the import lists in a fresh working directory. The server command compares each result, checks a second pass and recompiles both versions for the original Java target. Omit `--release 21` and `--compare` to check with the original target API as well.

```sh
for project in commons spring-core; do
    work="$(mktemp -d)"
    python3 tests/tools/imports.py --idea "$IDEA_HOME" --work "$work" "--$project"
    python3 tests/tools/imports.py "--$project" --release 21 --compare "$work/observed.tsv"
done
```

## Mixed-language checks

```sh
python3 tests/tools/interop.py --build --levels
python3 tests/tools/kotlin.py --build
python3 tests/tools/kotlin_calls.py --build
python3 tests/tools/annotations.py --compile
python3 tests/tools/facades.py --compile
python3 tests/tools/scala_calls.py --build
python3 tests/tools/scala3.py --build
python3 tests/tools/refactors.py --all
(
  export JAVA_HOME="$JDK17" PATH="$JDK17/bin:$PATH"
  python3 tests/tools/spark_bindings.py --build
  python3 tests/tools/spark.py --build --run
)
```

`transform.py` runs the original and revised Java callers after eight signature changes. An execution trace records calls to the receiver and arguments, including paths where null receivers and unboxing throw exceptions. The test also checks eager receiver capture, generic and unbound references, `super` calls, constructor references and literal defaults. `refactors.py` repeats the order check with Java callers of Java, Kotlin and Scala declarations. It also checks Java varargs with empty and expanded arguments, array arguments, Kotlin spread expressions and both Scala splice syntaxes.

The Spark test executes a small local job. The refactoring suite extracts a Java interface, changes the signature of its implementation and moves it across packages with live callers in three languages. It compiles and runs the same client before and after the edits for every pinned compiler pairing. After preparation, omit `--build` or `--compile` to reuse test data for the corresponding scripts. Rebuild compiler outputs after changing any source fixture or version.

## Real projects

```sh
python3 tests/tools/corpus.py --fetch --inspect --check commons-lang spring-framework \
    scala kotlin spark-3.5.6-2.12 spark-3.5.6-2.13 spark-4.0.0-2.13
python3 tests/tools/project_bindings.py
python3 tests/tools/project_bindings.py --symbols
python3 tests/tools/spring_corpus.py --build
python3 tests/tools/spring_corpus.py --symbols --compile
python3 tests/tools/kotlin_project.py --build --check-navigation --report aliases
python3 tests/tools/kotlin_project.py --expanded --check-navigation --check
JAVA_HOME="$JDK17" PATH="$JDK17/bin:$PATH" python3 tests/tools/scala_project.py --build --definitions --diagnostics
python3 tests/tools/scala_project.py --locals-only --structural --check-definitions --report locals
```

`corpus.py` verifies checkout revisions. `--inspect` tests indexing and syntax. Omit it to measure diagnostics, with `--output FILE` to keep a report. Java compiler transcripts use production sources and independent classpaths. The optional `project_bindings.py --oracle FILE` caches absolute paths and exact UTF-16 offsets. Use a fresh transcript after changing the checkout, source text, classpath or compiler settings. Even a formatting change can invalidate the saved positions. The Spring comparison uses published artifacts and pinned platform dependencies. It avoids running the checkout's Gradle scripts.

The Kotlin replay builds a test-only FIR checker with the pinned Kotlin compiler. It compiles the standard library from its common and JVM sources without the standard-library JAR, then requests each binding from the Rust server over stdio. The compiler probe reports captured upper bounds and intersection types as well as ordinary class and type parameter names. The Scala replay uses typed trees from the Scala compiler. `--locals-only` selects a separate set of local bindings. `--structural` renders parent types of intersections, bounds of existential types and the decoded operator names. For a Scala 2.12 tuple header with one named binder, it checks that identifier when the compiler supplies the opening parenthesis. `--check-definitions` fails if any compiler-provided declaration differs. Both replays compare UTF-16 locations and store differences under `target/matrix/kotlin-corpus` or `target/matrix/scala-corpus`. Omit `--build` to reuse a transcript after a server change. The `--check-navigation` option requires every site to resolve, every checked source position to match and zero error diagnostics. Type differences and uncertain results remain in the report. Add `--check` to fail on any difference. For Kotlin, `--expanded` asks the replay to compare underlying types as expanded by the compiler. Keep the unexpanded report to review alias names. See the [compatibility report](../docs/COMPATIBILITY.md) before interpreting counts.

## Timing and packaging

See [benchmarks](../docs/BENCHMARKS.md) for reproduction and latency gates. `python3 tests/tools/bench.py` without `--reference` is a smaller smoke test using 300 one-class JARs. It does not import Gradle.

```sh
python3 scripts/package.py
tests/tools/install.sh target/dist/java-lsp-0.1.0-"$(rustc -vV | awk '/^host/ {print $2}')".tar.gz
```

The installer test uses a throwaway prefix and verifies upgrade, rollback and error recovery. For cross builds, pass one or more Rust triples to the packaging script after installing the targets and applicable linkers. The CI workflow also replays stdio tests against the extracted binary.
