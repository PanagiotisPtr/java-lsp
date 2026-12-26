# Editor integration

Start `java-lsp --stdio` and send LSP JSON-RPC messages with `Content-Length` framing. Supply `workspaceFolders` or `rootUri`. With no workspace root the server can still analyze open buffers and installed platform APIs. URI parameters use absolute `file:` URIs.

## File synchronization

Send `didOpen`, ordered incremental or full `didChange` notifications, `didSave` and `didClose`. Positions are zero-based UTF-16 code units. Use increasing document versions. Closing a document drops its unsaved overlay. If that document changes during a request, the server can report `ContentModified`. For a request on another document it keeps the original cursor and rechecks the result against the current workspace, including after a source download. Attach all three languages to a single server for live resolution and cross-language edits. Workspace folder changes and watched-file notifications refresh the disk snapshot.

If a workspace and an open buffer reach the same file through different directory symlinks, the server uses one index entry and returns the open URI in locations and edits. It rejects conflicting opens and blocks refactoring while both paths are open. Close the duplicate buffer to continue. Reopen a workspace after changing its directory symlink. An import or source download requires the same resolved workspace path that the client opened.

The server honors completion snippets, Markdown hover, hierarchical document symbols, versioned workspace edits, file operations and progress capabilities. It supports pull diagnostics with `previousResultId`, or push diagnostics for clients without pull support. When clients support `workspace/diagnostic/refresh`, edits to several open files are combined into a single refresh after 60 ms of inactivity. Closing an unsaved overlay can also refresh the remaining file. A late pull for a document that has left the workspace receives an empty full report. Forward `$/cancelRequest` for superseded work. Discard outdated responses and request again against the latest document when the server reports a content change or a busy queue.

Use `sortText` for Java completion order. If the context gives an expected result type, matching proposals form the first group. Other visible options remain available for chained expressions and incomplete code. When completing in the middle of an identifier, apply `textEdit` to the entire returned range. Existing argument lists are preserved, including a comment between the method name and the opening parenthesis. Honor `insertTextFormat` and `additionalTextEdits` for snippets and imports. The bundled Neovim adapter requests `experimental.javaLsp.completionEdits` for clients that replace only the typed prefix.

In Java enum switches the server suggests unused constants, including after a comma. Elsewhere an enum value may require a qualifier and a new import. Filter on `filterText` or `label` and preserve `insertText`, `textEdit` and `additionalTextEdits`. For annotation arguments, completion skips attributes already supplied, preserves an existing `=` and offers both boolean values.

Send the selected completion item back unchanged to `completionItem/resolve` for documentation. Keep its opaque `data` field. The server checks the originating buffer's version and looks up the matching overload in live files or locally available dependency sources, including attached JDK sources. It leaves stale items unchanged. Selecting an item never starts a download. Request Markdown or plain text with `textDocument.completion.completionItem.documentationFormat`. Hover and signature help also consult inherited documentation.

After `new ` the server looks for concrete implementations of the expected type in live files and on the target classpath. For example, `List<String> names = new ` promotes `ArrayList<>()` with an import. While dependency headers load, honor `isIncomplete` and request again as the user types. The search visits up to 256 related types. Constructor placeholders still need values when there is no accessible no-argument overload.

Hover and signature help show matching `@param` descriptions from attached Javadoc. A parameter name in a block tag supports definition, hover, references and rename. This includes type parameters and record components. A signature edit moves existing parameter descriptions with their parameters, removes dropped tags and leaves prose alone. The server leaves documentation for new parameters to the author.

Definition and hover recognize type and member references in `{@link}`, `{@linkplain}`, `{@value}`, `@see`, `@throws` and `@exception`, plus Markdown references like `[List#add(Object)]`. A parameter list selects by signature. A name with multiple matching overloads returns a list of definition locations and does not support rename. Dependency links use the same local sources, trust and offline settings as Java calls.

For a unique source target, references, document highlights and rename include attached Java documentation. Select the owner, nested class, member or parameter type in a link to act on that symbol. Change Signature also updates explicit parameter lists, including links inside moved parameter descriptions. The server verifies each edited link against the new declarations and refuses changes that would leave a previously unique destination ambiguous. Labels and ordinary prose remain untouched.

Explicit Java type arguments apply to completion, its documentation and signature help. For example, `Collections.<String>emp` offers `emptyList()` and `emptySet()`. Supplying two arguments such as `<String,List<Long>>` offers map factories. The server checks the number of arguments and declared bounds before offering an overload.

For Java method references, request completion immediately after `::`. A trigger on a single colon returns no items. The server checks the target interface's parameters, result and checked exceptions. For example, `values.map(String::)` can use the enclosing result type before a method name exists. An `Optional<Integer>` target promotes `hashCode` and `length` for string values. Selecting a method or `new` leaves the reference free of parentheses. When no target can be resolved, use the basic method list.

With `snippetSupport`, enter at least two characters and select a live or postfix template from completion. For example, `psvm` generates a main method, `sout` prints a value, `ready.if` wraps a boolean in a condition, `users.for` iterates and `stream.twr` creates a try-with-resources block. `text.trim().var` introduces a local variable. Variable extraction also works in a direct return or first argument of an unqualified call. The server leaves a call alone if the edit would move an expression before a receiver or an earlier argument.

Apply `additionalTextEdits` alongside the snippet. Postfix expansion uses one edit for the receiver and another for the shortcut. A block can also replace a following semicolon. The primary edit and the receiver must be on the same line. A template with the same name as a method has a separate menu label. Review placeholder names and types before using the generated code.

Inside a Java class, type a method name such as `toStr` or `ru` to complete an override or implement an interface method. The menu shows one signature per available overload. Completion preserves a matching return type, access modifier or `@Override` already at the cursor. It also offers getters and setters for fields. Clients supporting snippets place the cursor at the first statement. The bundled adapter uses `experimental.javaLsp.legacySnippets` for Neovim 0.10, whose completion menu filters out expansions starting with annotations.

For missing Java types the server tries suitable imports first. If a member class in the same file is accessible but cannot be imported, a focused fix can qualify it with its enclosing class. It offers nested declarations as ordinary text edits. Creating a top-level class, record, interface, annotation or enum in a new sibling file requires `workspace.workspaceEdit.documentChanges`, `create` in `resourceOperations`, and `transactional` or `undo` failure handling. The create operation precedes a text edit with a null version. Clients must fail if the file appeared since the request.

Request `textDocument/codeAction` with `context.only` set to `["source.addMissingImports"]` to add unambiguous types or `["source.organizeImports"]` to optimize imports. Java organization follows code and Javadoc references, groups imports, and checks for changed bindings and new errors. It tries explicit imports when collapsing five ordinary or three static imports would change a binding. With unresolved code or an incomplete classpath, it keeps wildcard imports and any name that still occurs in the file. Syntax errors, module imports and comments interleaved with imports prevent reorganization. Kotlin and Scala organization sorts and deduplicates simple import statements.

In named Java modules, a focused `quickfix` can add a missing `requires` to the caller’s `module-info.java`. An unqualified reference may need an import in the caller too. The server checks both documents in the proposed workspace and offers separate choices for ambiguous names. This action never changes the provider’s exports or the build.

`ForCanBeForeach` checks Java loops that use an index or an explicit iterator. Request a quick fix at `for`. The edit can reuse an existing element declaration and preserve its `final` modifier, or introduce a new local with a unique name. It keeps explicit casts for raw iterators. Converting `List.get(i)` to an iterator can change behavior, as can advancing `next()` before a side effect or an early exit. These findings do not offer an automatic edit.

On Java 14 or later `MissingSerialAnnotation` offers `Annotate with @Serial` on recognized [serialization fields and methods](https://docs.oracle.com/en/java/javase/21/docs/api/java.base/java/io/Serial.html). The edit adds an import when needed and qualifies the annotation when the simple name is in use. On a shared field declaration it isolates the serialization field, preserving the initializer order.

On Java 16 or later `PatternVariableCanBeUsed` highlights a local initialized by a cast when a preceding `instanceof` establishes its type. Request a quick fix at the highlighted identifier. It reuses an existing pattern binding when safe, chooses a new name to avoid hiding fields and keeps explicit `final` modifiers on new bindings.

Use `refactor.rewrite` on a Java lambda or method reference. For example, `row -> row.size()` can become `Row::size`. The reverse action chooses fresh parameter names and preserves varargs and constructor calls. A bound receiver such as `next()::read` may need a temporary and an immediate null check. The server verifies the functional interface and referenced descriptors in a temporary snapshot and skips changes it cannot verify.

Clients implementing their own edit preview can set `experimental.javaLsp.previewWorkspaceEdits` to `true` in client capabilities. Callable rewrites, actions with multiple text edits and actions affecting other files then use a client command named `javaLsp.previewWorkspaceEdit` with arguments `[workspaceEdit, {uri, version}]`. Check the originating document version before showing and applying the preview. The Neovim adapter uses this to guard file creation and grouped undo.

## Optional initialization settings

All keys go in `initializationOptions`. Omit settings for automatic discovery.

| Key | Meaning |
| --- | --- |
| `trusted` | Boolean for all roots in this session. Avoid granting trust globally. |
| `trustedRoots` | Array of absolute paths or folder URIs. Used when `trusted` is absent. Roots outside the list stay local. |
| `offline` | Request offline imports, skip wrapper bootstrap and skip source downloads. The server looks for the pinned distribution in standard Gradle or Maven wrapper caches, then checks installed tools. Required plugins and artifacts must already be available. |
| `downloadSources` | Set to `false` to keep definition requests local. |
| `classpath` | Nonempty ordered array of JARs or directories. Each directory provides compiled classes at its root and JARs immediately inside it. Replaces automatic imports, retaining the Java platform. Relative paths resolve against each workspace root. |
| `release`, `javaHome` | Java API release as a number from 8 to 25 and an absolute JDK directory for local analysis. An explicit `release` overrides a local version pin. Imported compiler settings take precedence for build targets. |
| `preview` | Boolean for preview API access in unmanaged files. Build targets use their preview flag. Enabling this does not add unsupported preview syntax. |
| `kotlinVersion`, `scalaVersion` | Optional strings for language versions. Explicit settings precede target, source directive and library inference. |
| `kotlinModule`, `kotlinFlags` | Module name for JVM name mangling and an array of Kotlin feature flags. |
| `watchFiles` | Set to `false` to disable server-side filesystem watching. A client with dynamic registration supplies events for its own workspace folders. |
| `disabledInspections`, `ignoredSizeTypes` | Lists of inspection identifiers and fully qualified types to ignore for the collection size inspection. |

Local analysis and `--inspect` check `.java-version`, `.sdkmanrc`, `.tool-versions`, `.mise.toml` and `mise.toml` in the project root, in that order. A recognized Java major version selects the API level. Version-manager commands and paths in these files are ignored. The server looks for a matching installed JDK or uses a newer JDK’s `ct.sym`. A version pin also supplies a default for imported targets that specify neither a toolchain nor a release.

In trusted Maven projects, the [compiler plugin’s `jdkToolchain`](https://maven.apache.org/plugins/maven-compiler-plugin/compile-mojo.html#jdkToolchain) can override the project selection separately for main and test code. `javaLsp/projectModel` reports the selected `jdk` and target API `release` separately. A JDK 17 compiler targeting Java 11 still exposes the Java 11 API. When a required toolchain is missing or too old, the server marks the model incomplete and uses an available JDK for local help.

For [automatic toolchain selection](https://maven.apache.org/plugins/maven-toolchains-plugin/select-jdk-toolchain-mojo.html), the server checks Maven’s runtime, configured toolchains, installed JDK release files and `JAVA*_HOME` entries. It does not launch candidate JDKs to inspect their properties. In trusted sessions the server watches the toolchain and settings files reported by Maven, including paths selected with `-t` and `-gt`. Restart the server after changing its environment. Use `javaLsp.reload` after installing a JDK.

When trust is unspecified, handle `window/showMessageRequest` for each unfamiliar build root and each project declaring an external library or source attachment. Only the explicit **Trust and import** response allows execution. A separately opened nested workspace folder has its own trust decision. Automatic discovery in its parent skips it, even after the client removes it during the session. A trusted build may still run arbitrary project code, including scripts explicitly referenced in other directories, even in offline mode. Keep credentials and proxy settings in the existing build environment.

For [IntelliJ modules](https://www.jetbrains.com/help/idea/working-with-module-dependencies.html) without a build, `.idea/modules.xml` or a standalone `.iml` defines local targets. The model reports `build: "IntelliJ"` and IDs such as `core#main` and `core#test`. It uses project and module language levels, declared source and test roots, excluded folders, module libraries and `.idea/libraries/*.xml`. Compile and provided dependencies are visible from production code. Test sources can additionally see test dependencies and test sources of reachable modules. Runtime-only entries stay off the analysis classpath. Transitive lookup follows exported entries, including in cyclic graphs.

The importer recognizes `$PROJECT_DIR$`, `$MODULE_DIR$`, `$MAVEN_REPOSITORY$` and `$USER_HOME$`. External library paths require trust and module sources stay inside the project. Build models take precedence over IntelliJ metadata. Changes to library definitions, module membership, source roots and language levels trigger a rescan. IDE global settings and plugins are never loaded.

For unmanaged folders the server reads `.vscode/settings.json` with comments and trailing commas. [Java project settings](https://code.visualstudio.com/docs/java/java-project#_manage-dependencies-for-unmanaged-folder) can specify `java.project.referencedLibraries` as a list of JAR paths and globs or an object with `include`, `exclude` and `sources`. The first matching include determines precedence, then paths sort within each pattern. A configured source archive is excluded from the binary classpath. Globs skip symlinks. External directories require trust. Use relative paths, absolute paths or the `${workspaceFolder}/` prefix. The server never executes editor tasks or expands arbitrary environment variables.

[Source folders](https://github.com/redhat-developer/vscode-java#supported-vs-code-settings) under `java.project.sourcePaths` limit which files provide project declarations. `java.project.outputPath` excludes compiler output. `java.configuration.runtimes` can set a default `JavaSE-…` release, with a matching installed JDK path honored after trust. Explicit release options and project version pins take precedence. Build projects retain their build model. A declared Eclipse classpath takes precedence over VS Code settings.

For Eclipse projects with both `.project` and `.classpath`, open the folder containing the related projects. Each project name must be unique. For example, `<classpathentry kind="src" path="/Core"/>` resolves the project whose `.project` names it `Core`. This works with live source files before the first build. The model reports `build: "Eclipse"` and IDs such as `Core#main`. A missing or ambiguous project name appears in `unresolved`. An independently opened workspace folder is outside this search.

The model follows [exported entries](https://help.eclipse.org/latest/topic/org.eclipse.jdt.doc.isv/reference/api/org/eclipse/jdt/core/IClasspathEntry.html) and respects source folder inclusion and exclusion patterns and separate output directories. A [`test` entry](https://help.eclipse.org/latest/topic/org.eclipse.jdt.doc.isv/reference/api/org/eclipse/jdt/core/IClasspathAttribute.html#TEST) is only available to tests. [`without_test_code`](https://help.eclipse.org/latest/topic/org.eclipse.jdt.doc.isv/reference/api/org/eclipse/jdt/core/IClasspathAttribute.html#WITHOUT_TEST_CODE) excludes test code reached through that project reference. An independent reference can still expose that code. Java compiler preferences under `.settings/org.eclipse.jdt.core.prefs` override the JavaSE execution environment. Project version pins and explicit release options take precedence. Build projects retain their build model. Custom Eclipse containers, plugin-defined classpaths and access rules are outside this importer.

Eclipse `.classpath` entries can use absolute paths or linked resources from `.project`. For `kind="var"` the importer recognizes `M2_REPO`, `GRADLE_USER_HOME` and `IVY_HOME`. It checks the corresponding environment variable and then its conventional home directory. `MAVEN_REPO_LOCAL` also overrides the default `~/.m2/repository`. References outside the workspace require trust, including when offline. An unresolved library appears by filename in `unresolved`. Reopening without trust disables those external entries.

A trusted Gradle or Maven import can link a module in a sibling checkout. The server indexes the declared source directories inside that module and watches them for changes, including when a client supplies events only for the open folder. It skips unrelated directories, symlink escapes and modules owned by a separate workspace folder. If you reopen the project without trust, cached build targets remain available but the server skips external source scans and marks affected targets incomplete.

Through `workspace/executeCommand`, send `javaLsp.trust` with the root URI as its first argument, `javaLsp.reload` with no arguments, or `javaLsp.offline` with a boolean. Trust is session-local. Reload forces a scan and reimport of trusted builds. Quitting the server clears in-memory trust. `javaLsp.showCause` and `javaLsp.ignoreSizeType` are also used by returned code actions.

## Dependency navigation

A `textDocument/definition` or `textDocument/typeDefinition` request waits for the selected classpath and any source lookup. The server replies once with a standard file location. If the first request needs a pending build import, it waits for the trust response and any approved import, including in offline mode. Definitions already available in the workspace still work during the prompt. Clients can cancel the request. The Neovim adapter disables modelines, swap and edits for these files.

Send `textDocument/didOpen` for each returned source URI on the same connection. The server keeps the originating target’s ordered classpath for as long as that document is open. Follow another definition from there to navigate through transitive libraries, even across languages. Closing the original caller leaves the library’s context intact. A different target or dependency version can produce a different URI for the same source text. A superseded context cannot start new downloads. Reopen from the project to use a refreshed classpath.

Clients that need to choose which server to attach before loading a library can advertise `experimental.javaLsp.dependencyBuffers: true` in client capabilities. The server sends `javaLsp/dependency` with `{"uri":"file:///…"}` before returning a dependency location. The Neovim adapter uses this notification to attach the originating client. Standard clients can open the returned URI directly.

- Local lookup covers JDK source ZIPs, IntelliJ `SOURCES`, VS Code Java `sources` and Eclipse `sourcepath` attachments (source JARs, ZIPs and folders) on JARs or class directories, sources embedded in JARs, adjacent source archives, previous verified downloads and matching Maven, Gradle, Ivy and Coursier caches.
- In trusted online builds, managed dependencies use the existing resolver. The server keeps resolved coordinates for custom Maven caches and file repositories, requests Maven classifiers against the consuming module’s POM and uses `test-sources` for test JARs. For unmanaged JARs, the server reads Maven metadata and checks the published binary fingerprint before downloading the sources classifier over HTTPS from Maven Central. For a distribution build with a different fingerprint, it can compare a temporary copy of the exact published artifact against the local JAR. Every class, Scala TASTy and Kotlin module entry must match by path and uncompressed bytes, including multi-release variants. When metadata is absent, it can look up the binary fingerprint at `central.sonatype.com`. The server sends coordinates or a SHA-1 fingerprint, never the contents of the binary. Repository fingerprints are matching identifiers. HTTPS authenticates the connection.
- For an unmanaged root without external library entries, a trust prompt appears only when local lookup misses and downloads are enabled. Answer `window/showMessageRequest` to finish that same jump. Declining, setting `trusted` to `false`, using `offline` or disabling `downloadSources` keeps source lookup local.
- Managed classifiers stay in their build tool’s cache. Direct downloads for unmanaged JARs live under `$XDG_CACHE_HOME/java-lsp/source-jars-v1`, keyed by binary fingerprint. Extracted documents live under `java-lsp/sources-v1` in the same cache. The default cache root is `~/.cache`. No source JAR is written into the project. Restarting offline reuses verified downloads.
- Unpublished or mismatched artifacts, failed lookups, and missing declarations fall back to a read-only Java API outline. This view has signatures and available parameter names, without implementation bodies. The direct repository lookup has a 12-second deadline and a 64 MiB source archive limit. Individual source files are limited to 4 MiB. `javaLsp.reload` allows another attempt after a failed download.

## Inspecting a dependency

The following request helps explain why an import is offered for a test class or absent in production.

```json
{
  "jsonrpc": "2.0",
  "id": 21,
  "method": "javaLsp/projectModel",
  "params": {
    "textDocument": {"uri": "file:///work/src/test/java/demo/JobTest.java"},
    "className": "org.apache.spark.sql.SparkSession",
    "includeAnalysis": true
  }
}
```

`localRoot` gives the URI of the selected local project, including unmanaged projects inside a larger workspace. Read `buildRoot`, `target`, `scope`, `sourceRoots`, `sourceDependencies`, `release` and `jdk` for the requesting document. Pass `className` for a qualified class or `position` to infer the class at the cursor. A method or field selects its declaring class. An explicit `className` takes precedence. The returned `className` identifies the lookup. The field `origin` distinguishes `source`, `jdk`, `build`, `unmanaged` and explicit `classpath` entries. A selected workspace declaration has a `source` location and, when imported, a `dependencyTarget`. Binary dependencies report `archive` and available `coordinates`. `dependencyModule` identifies the Java module when known. Unknown values can be null. `stale` indicates an outstanding or failed update of the owning build. `incomplete` warns that analysis data is missing for the requested file. `unresolved` lists missing or unreadable classpath entries, Maven or Gradle module coordinates or a configuration name if coordinates are unavailable. A missing test dependency can leave production analysis complete. Compiled directories use package-relative paths, such as `classes/org/example/Api.class` for a `classes` entry. Directories with linked packages or symlinked class files are rejected. For local Eclipse projects the `test` attribute on a classpath entry marks a test-only source directory or library. `scope` reports `main` or `test` for a project with these declarations. Trusted sessions retry partial resolution on restart or `javaLsp.reload`. For an indexed Java document, `includeAnalysis` adds the version, source count and a `limited` flag for partial analysis. The model describes selected artifacts. Existing JARs elsewhere on disk need not belong to this target.

`shadowed` lists other copies of the class in classpath order. The first matching JAR or compiled directory wins when there is no source declaration. If multiple visible source declarations conflict, `ambiguous` is true, `sourceCandidates` lists their locations and the server leaves `origin` and `archive` unset. Go-to-definition on the type returns those locations. Java declarations report `duplicate-class` and the server refuses refactoring in the affected file. A legitimate Kotlin multifile facade or expect/actual pair can have multiple source files without a conflict.

## Additional requests

These extensions are experimental. A position request has `textDocument` and `position` as in standard LSP. Editing requests return a `WorkspaceEdit` for the client to preview and apply. Include the relevant document version when available. A client that supports versioned edits must verify the versions before applying the changes. Public class file renames and moves need `documentChanges`, resource operation `rename` and failure handling `transactional` or `undo`.

| Method | Input and result |
| --- | --- |
| `javaLsp/resolve` | Position. Inspect a binding's result type, declaration, parameters and JVM descriptor when available. `includeLocation: false` skips optional source lookup. Use standard definition requests for navigation. |
| `javaLsp/beans` | Position on a supported Spring declaration, injection point or bean lookup. Returns candidate locations, names, type, qualifiers and selection flags. A lookup or injection reports `unique`, `collection`, `ambiguous` or `unresolved`. |
| `javaLsp/prepareChangeSignature` | Position. Returns the resolved declaration's name, owner, parameters, return type and version. |
| `javaLsp/changeSignature` | Position plus `parameters`, optional `newName` and the declaration `version` from preparation. |
| `javaLsp/move` | Document plus `newPackage` or `newUri`. Moves one compilation unit within its source root, preserving its filename. |
| `javaLsp/extract` | Document and `range`. Use `kind` of `variable`, `constant`, `method`, `parameter` or `interface`, with an optional `name`. Interface extraction also accepts a `position`. |
| `javaLsp/inline` | Position on a supported local variable, private static constant or private method. |
| `javaLsp/generate` | Class position. Choose `kind` from `getters`, `setters`, `accessors`, `constructor`, `toString`, `equalsHashCode`, `all`, `implement`, `override` and `delegate`. Optional `fields` or `methods` select members. |

For method generation, `methods` accepts names for all overloads or signatures such as `add(String)` and `read(byte[],int,int)`. Use the erased parameter types after substituting receiver arguments. Both fully qualified names and unambiguous in-scope spellings work. `override` requires a selection. `delegate` forwards calls to one instance field named by `fields`. Omit `methods` to implement missing abstract methods from that field. Selecting a field in a Java class also offers delegation under `source.generate` when applicable. When implementing abstract JavaBeans accessors, the generator uses a matching instance field of the exact type and avoids writes to final fields. Review the generated methods. Other abstract methods default to throwing `UnsupportedOperationException` until implemented.

Inline replaces verified uses in the open Java document and removes the declaration. Constants must have a primitive or `String` type and a supported literal initializer. Private methods can contain local declarations and expression statements, with a final return expression for value methods. Where necessary the edit introduces typed locals to evaluate arguments once, in order. Unsupported control flow, ambiguous references, detached comments, complex receivers and changes to resolved overloads can prevent inlining.

For Spring, `textDocument/implementation` on a supported injection point or `getBean(Type.class)` shows the selected candidates. Definition on the class literal remains Java navigation. String completion distinguishes qualifiers from registered names and aliases. The server models declarations in the workspace statically. It never creates an application context. Changing a registered name may add an explicit `name` to `@Resource` to preserve its target. Renames that would silently switch a known injection are rejected. Computed strings and application-specific registration still need review.

For [Extract Parameter](https://www.jetbrains.com/help/idea/extract-parameter.html), use `kind: "parameter"` with the range of one Java expression. Include `version` from the open document. This replaces the selected occurrence with a new parameter, inserted before any varargs, and supplies the old value at each resolved call. It can adapt Java method references and update explicit Javadoc signatures. For example, extracting `x * x` from `square(int x)` changes `square(n)` to `square(n, n * n)`. An argument with side effects can require a local variable.

Set `delegate: true` to retain the old signature and pass the selected value to a new overload. Existing callers, method references and explicit Javadoc links keep the old signature. For example, `square(int x)` now returns `square(x, x * x)`. This option supports ordinary constructors and non-overridable methods, including static methods. Varargs, annotated or synchronized declarations, known hiding or override conflicts, ambiguous links and changes to resolved calls can prevent this edit. Check for callers or subclasses outside the workspace before publishing a new overload.

Use a literal, a supported constant expression, or arithmetic and comparisons on unchanged primitive parameters. For Kotlin and Scala callers, the server can translate supported Java constants to literals in the caller's language. Rewriting callers for computed expressions using parameters requires Java callers. Use a forwarding overload to keep calls in other languages unchanged. The server refuses edits that could change evaluation order, constant string identity or overload selection. Review public signature changes for users outside the indexed workspace.

For `kind: "interface"`, position the cursor on a named type to extract its declared public instance methods, on one method for a single overload, or select a range containing the method names. An optional `methods` array selects all declared overloads of each given name. The edit creates a public interface in the same directory and changes the original type in one transaction. File creation and rollback support are required. The server refuses signatures that do not compile in the new scope.

For a signature change, send the desired parameter order. Each integer denotes an existing zero-based parameter index. An object can rename or retype an existing parameter. Omitting an existing index removes that parameter. A new parameter requires a literal default for existing callers, written as source code.

```json
{
  "textDocument": {"uri": "file:///work/src/main/java/demo/Greeting.java"},
  "position": {"line": 6, "character": 17},
  "version": 4,
  "parameters": [
    1,
    {"index": 0, "name": "text"},
    {"name": "suffix", "type": "String", "defaultValue": "\"!\""}
  ]
}
```

For a direct Java method call in a block, changing parameter order or removing an argument may introduce typed local variables. These preserve the original receiver, argument evaluation order and conversions, including unboxing that can throw. The edit can also qualify fields hidden by a new parameter. The server verifies existing bindings and checks that the same methods override each other in the revised workspace.

For Java varargs, keep the same trailing parameter last and preserve its type. You can rename it and edit the fixed parameters. For example, `[1, 0, 2]` swaps the first two parameters of `pack(int a, int b, int... rest)`. The edit preserves any trailing arguments, including array and spread expressions in Kotlin and Scala callers.

An explicit signature change can adapt a Java method or constructor reference to a lambda. For example, swapping two parameters changes `this::join` to `(left, right) -> this.join(right, left)`. The edit keeps the original functional interface and evaluates a bound receiver once when the reference is created. A direct assignment, initializer, cast or return must supply a known target type. The server declines cases such as an overloaded enclosing call or a conditional receiver it cannot safely capture. Parameter names alone do not require a lambda. Automatic compiler fixes never perform this conversion.

The server can refuse ambiguous or unsafe edits. This includes moving computations out of a conditional, changing execution order in a larger expression and dropping a parameter still used in the method. On a refusal, leave files untouched. If another edit or build refresh intervenes, repeat preparation before retrying.
