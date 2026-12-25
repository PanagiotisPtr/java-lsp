package probe;

import com.intellij.codeInsight.completion.*;
import com.intellij.codeInsight.daemon.impl.*;
import com.intellij.codeInsight.lookup.*;
import com.intellij.codeInsight.template.TemplateActionContext;
import com.intellij.codeInsight.template.impl.TemplateManagerImpl;
import com.intellij.codeInsight.template.postfix.templates.JavaPostfixTemplateProvider;
import com.intellij.openapi.util.*;
import com.intellij.openapi.Disposable;
import com.intellij.patterns.ElementPattern;
import com.intellij.codeInspection.*;
import com.intellij.codeInspection.ex.LocalInspectionToolWrapper;
import com.intellij.ide.impl.ProjectUtil;
import com.intellij.openapi.application.*;
import com.intellij.openapi.editor.*;
import com.intellij.openapi.progress.*;
import com.intellij.openapi.project.*;
import com.intellij.openapi.vfs.*;
import com.intellij.profile.codeInspection.InspectionProjectProfileManager;
import com.intellij.psi.*;
import com.intellij.refactoring.rename.RenamePsiElementProcessor;
import com.intellij.util.containers.MultiMap;
import java.nio.file.*;
import java.util.*;

/** Runs only in the isolated comparison IDE. No IDE classes ship with the LSP. */
public final class EditorProbe implements ApplicationStarter {
    public boolean isHeadless() { return true; }
    public int getRequiredModality() { return NOT_IN_EDT; }
    public String getCommandName() { return "java-lsp-probe"; }

    public void main(List<String> args) {
        try {
            Path root = Path.of(args.get(1)).toAbsolutePath();
            Project project = Objects.requireNonNull(ProjectUtil.openOrImport(root));
            DumbService dumb = DumbService.getInstance(project);
            dumb.waitForSmartMode();
            var app = ApplicationManager.getApplication();
            var lines = new ArrayList<String>();
            Path parameters = root.resolve("src/sample/Parameters.java");
            Path mode = root.resolve("parameter-checks.txt");
            if (Files.exists(mode)) {
                boolean delegate = Files.readString(mode).equals("delegate");
                PsiJavaFile file = javaFile(project, parameters);
                for (String line : Files.readAllLines(parameters)) {
                    if (!line.strip().startsWith("// ")) continue;
                    String[] spec = line.strip().substring(3).split("\\|", 3);
                    app.invokeAndWait(() -> extractParameter(project, file, spec, delegate));
                }
                app.invokeAndWait(() -> {
                    for (PsiMethod m : file.getClasses()[0].getMethods()) {
                        lines.add(m.getName() + "\t" + m.getParameterList().getText() + "\t"
                            + m.getBody().getText().replaceAll("\\s+", " "));
                    }
                });
                Files.write(Path.of(args.get(2)), lines);
                System.exit(0);
            }
            Path importTests = root.resolve("import-checks.txt");
            if (Files.exists(importTests)) {
                var style = com.intellij.psi.codeStyle.JavaCodeStyleManager.getInstance(project);
                for (String path : Files.readAllLines(importTests)) {
                    PsiJavaFile file = javaFile(project, root.resolve(path));
                    dumb.runReadActionInSmartMode(() -> {
                        PsiImportList result = style.prepareOptimizeImportsResult(file);
                        if (result == null) result = file.getImportList();
                        String text = result.getText().strip().replace("\n", "|");
                        lines.add(path.replaceFirst("^src/(sample/)?", "") + "\t" + (text.isEmpty() ? "-" : text));
                    });
                }
                Files.write(Path.of(args.get(2)), lines);
                System.exit(0);
            }
            Path inputs = root.resolve("module-checks.txt");
            if (Files.exists(inputs)) {
                for (String path : Files.readAllLines(inputs)) {
                    PsiJavaFile file = javaFile(project, root.resolve(path));
                    dumb.runReadActionInSmartMode(() -> {
                        for (PsiField field : file.getClasses()[0].getFields()) {
                            var ref = field.getTypeElement().getInnermostComponentReferenceElement();
                            PsiElement target = ref.resolve();
                            String name = target instanceof PsiClass c ? c.getQualifiedName() : "-";
                            lines.add(path + "\t" + ref.getText() + "\t" + name);
                        }
                    });
                }
                Files.write(Path.of(args.get(2)), lines);
                System.exit(0);
            }
            var sample = root.resolve("src/sample");
            PsiJavaFile file = javaFile(project, sample.resolve("Completion.java"));
            PsiJavaFile checks = javaFile(project, sample.resolve("Checks.java"));
            PsiJavaFile examples = javaFile(project, sample.resolve("Templates.java"));
            PsiJavaFile functions = javaFile(project, sample.resolve("Functions.java"));
            Editor[] editor = new Editor[1];
            app.invokeAndWait(() -> {
                Document document = PsiDocumentManager.getInstance(project).getDocument(file);
                editor[0] = EditorFactory.getInstance().createEditor(document, project);
            });
            ProgressManager.getInstance().runProcess(() -> dumb.runReadActionInSmartMode(() -> {
                completion(lines, project, file, editor[0]);
                templates(lines, examples);
                functions(lines, project, functions);
                conflicts(lines, file);
                inspections(lines, project, checks);
            }), new EmptyProgressIndicator());
            app.invokeAndWait(() -> EditorFactory.getInstance().releaseEditor(editor[0]));
            repairs(lines, project, javaFile(project, sample.resolve("Repairs.java")));
            Files.write(Path.of(args.get(2)), lines);
            System.out.println("Recorded " + lines.size() + " observations");
            System.exit(0);
        } catch (Throwable t) {
            t.printStackTrace();
            System.exit(1);
        }
    }

    private static void extractParameter(Project project, PsiJavaFile file, String[] spec, boolean delegate) {
        PsiMethod m = file.getClasses()[0].findMethodsByName(spec[0], false)[0];
        PsiCodeBlock body = m.getBody();
        int start = body.getTextOffset() + body.getText().indexOf(spec[2]);
        PsiExpression expression = Objects.requireNonNull(com.intellij.psi.util.PsiTreeUtil.findElementOfClassAtRange(
            file, start, start + spec[2].length(), PsiExpression.class));
        var processor = new com.intellij.refactoring.introduceParameter.IntroduceParameterProcessor(
            project, m, m, expression, expression, null, false, spec[1],
            com.intellij.refactoring.introduceVariable.IntroduceVariableBase.JavaReplaceChoice.NO,
            0, false, delegate, false, expression.getType(), it.unimi.dsi.fastutil.ints.IntList.of());
        processor.setPreviewUsages(false);
        processor.run();
        PsiDocumentManager.getInstance(project).commitAllDocuments();
    }

    private static PsiJavaFile javaFile(Project project, Path name) {
        VirtualFile file = Objects.requireNonNull(LocalFileSystem.getInstance().refreshAndFindFileByNioFile(name));
        return ReadAction.compute(() -> (PsiJavaFile)Objects.requireNonNull(PsiManager.getInstance(project).findFile(file)));
    }

    /** Headless session for the completion service. UI events have no listener. */
    private static final class Session extends UserDataHolderBase implements CompletionProcessEx, AutoCloseable {
        final Editor editor;
        final OffsetsInFile host;
        final OffsetMap map;
        final Disposable disposable = Disposer.newDisposable();
        CompletionParameters parameters;
        Session(Editor editor, PsiFile file, int offset) {
            this.editor = editor;
            map = new OffsetMap(editor.getDocument());
            map.addOffset(CompletionInitializationContext.START_OFFSET, offset);
            map.addOffset(CompletionInitializationContext.SELECTION_END_OFFSET, offset);
            host = new OffsetsInFile(file, map);
        }
        public boolean isAutopopupCompletion() { return false; }
        public Project getProject() { return editor.getProject(); }
        public Editor getEditor() { return editor; }
        public Caret getCaret() { return editor.getCaretModel().getPrimaryCaret(); }
        public OffsetMap getOffsetMap() { return map; }
        public OffsetsInFile getHostOffsets() { return host; }
        public Lookup getLookup() { return null; }
        public void registerChildDisposable(java.util.function.Supplier<? extends Disposable> s) { Disposer.register(disposable, s.get()); }
        public void itemSelected(LookupElement item, char c) {}
        public void addAdvertisement(String text, javax.swing.Icon icon) {}
        public CompletionParameters getParameters() { return parameters; }
        public void setParameters(CompletionParameters p) { parameters = p; }
        public void scheduleRestart() {}
        public void prefixUpdated() {}
        public void addWatchedPrefix(int start, ElementPattern<String> pattern) {}
        public void close() { Disposer.dispose(disposable); map.dispose(); }
    }

    private static void completion(List<String> out, Project project, PsiJavaFile file, Editor editor) {
        var marks = java.util.regex.Pattern.compile("(\\w*)/\\*([?~%!^+])(\\w+)\\*/").matcher(file.getText());
        while (marks.find()) {
            String prefix = marks.group(1), key = marks.group(3);
            boolean declaration = marks.group(2).equals("%");
            boolean constants = "!^".contains(marks.group(2));
            boolean attributes = marks.group(2).equals("+");
            boolean smart = "~!".contains(marks.group(2));
            int offset = marks.end(1);
            // Include the completion suffix the IDE supplies while parsing
            // an unfinished identifier, e.g. the keyword in number.int|.
            String text = file.getText();
            var copy = PsiFileFactory.getInstance(project).createFileFromText(
                    text.substring(0, offset) + CompletionUtilCore.DUMMY_IDENTIFIER_TRIMMED + text.substring(offset), file);
            var position = Objects.requireNonNull(copy.findElementAt(prefix.isEmpty() ? offset : offset - 1));
            try (var session = new Session(editor, file, offset)) {
                var params = new CompletionParameters(position, file, smart ? CompletionType.SMART : CompletionType.BASIC, offset, 1, editor, session);
                session.setParameters(params);
                var results = new TreeSet<String>();
                var types = new TreeSet<String>();
                CompletionService.getCompletionService().performCompletion(params, result -> {
                    var element = result.getLookupElement();
                    if (declaration) {
                        if (element.getAllLookupStrings().stream().noneMatch(s -> s.startsWith(prefix))) return;
                        var display = new LookupElementPresentation();
                        element.renderElement(display);
                        String tail = display.getTailText();
                        if (tail != null && tail.endsWith(" {...}")) {
                            results.add(display.getItemText() + tail.substring(0, tail.length() - 6));
                        }
                        return;
                    }
                    String s = element.getLookupString();
                    if (constants) {
                        if (!(element.getPsiElement() instanceof PsiEnumConstant e)) return;
                        s = e.getName();
                    }
                    if (!s.startsWith(prefix)) return;
                    results.add(s);
                    if (result.getLookupElement().getPsiElement() instanceof PsiClass cls &&
                            cls.getQualifiedName() != null) {
                        types.add(cls.getQualifiedName());
                    }
                });
                if (constants || attributes) {
                    out.add((constants ? "enum" : "attribute") + "\t" + key + "\t" + String.join(",", results));
                    continue;
                }
                if (declaration) {
                    out.add("declaration\t" + key + "\t" + (results.isEmpty() ? "-" : String.join("|", results)));
                    continue;
                }
                for (String type : types) out.add((smart ? "smartType\t" : "type\t") + key + "\t" + type);
                String labels = smart && results.isEmpty() ? "-" : String.join(",", results);
                out.add((smart ? "smart\t" : "completion\t") + key + "\t" + labels);
            }
        }
    }

    private static void templates(List<String> lines, PsiJavaFile file) {
        var provider = new JavaPostfixTemplateProvider();
        var document = PsiDocumentManager.getInstance(file.getProject()).getDocument(file);
        var marks = java.util.regex.Pattern.compile("/\\*([+@])(\\w+)\\*/").matcher(file.getText());
        while (marks.find()) {
            int offset = marks.start();
            String key = marks.group(2);
            var results = new TreeSet<String>();
            if (marks.group(1).equals("+")) {
                var place = Objects.requireNonNull(file.findElementAt(offset - 1));
                for (var template : provider.getTemplates()) {
                    if (template.isApplicable(place, document, offset)) {
                        results.add(template.getKey());
                    }
                }
            } else {
                var context = TemplateActionContext.expanding(file, offset);
                for (var template : TemplateManagerImpl.listApplicableTemplateWithInsertingDummyIdentifier(context)) {
                    results.add(template.getKey());
                }
            }
            lines.add("template\t" + key + "\t" + String.join(",", results));
        }
    }

    private static void functions(List<String> out, Project project, PsiJavaFile file) {
        var tools = List.of(
            new LocalInspectionToolWrapper(new LambdaCanBeMethodReferenceInspection()),
            new LocalInspectionToolWrapper(new com.siyeh.ig.style.MethodRefCanBeReplacedWithLambdaInspection()));
        var issues = InspectionEngine.inspectEx(tools, file, InspectionManager.getInstance(project), true,
                                               ProgressManager.getInstance().getProgressIndicator());
        for (var entry : issues.entrySet()) {
            for (ProblemDescriptor problem : entry.getValue()) {
                var fixes = problem.getFixes();
                var owner = com.intellij.psi.util.PsiTreeUtil.getParentOfType(problem.getPsiElement(), PsiMethod.class);
                if (owner == null || fixes == null) continue;
                for (var fix : fixes) out.add("function\t" + owner.getName() + "\t" + fix.getName());
            }
        }
    }

    private static void conflicts(List<String> out, PsiJavaFile file) {
        PsiMethod symbol = file.getClasses()[0].findMethodsByName("renameTarget", false)[0];
        var processor = RenamePsiElementProcessor.forElement(symbol);
        for (String name : List.of("reserved", "overloaded", "available")) {
            MultiMap<PsiElement, String> conflicts = new MultiMap<>();
            processor.findExistingNameConflicts(symbol, name, conflicts, Map.of(symbol, name));
            out.add("conflict\t" + name + "\t" + !conflicts.isEmpty());
        }
    }

    @SuppressWarnings("deprecation")  // Pinned IDE reference fix registrar.
    private static void repairs(List<String> out, Project project, PsiJavaFile file) throws Exception {
        var document = PsiDocumentManager.getInstance(project).getDocument(file);
        List<HighlightInfo> results = new ArrayList<>();
        ProgressManager.getInstance().runProcess(() -> HighlightingSessionImpl.runInsideHighlightingSession(file,
                com.intellij.codeInsight.multiverse.CodeInsightContexts.defaultContext(),
                null, new ProperTextRange(0, document.getTextLength()), false,
                session -> ReadAction.run(() -> {
                    var issues = new com.intellij.codeInsight.daemon.impl.analysis.HighlightInfoHolder(file);
                    for (var base : HighlightVisitor.EP_HIGHLIGHT_VISITOR.getPoint(project).getExtensionList()) {
                        if (!base.suitableForFile(file)) continue;
                        var visitor = base.clone();
                        visitor.analyze(file, false, issues, () -> file.accept(new PsiRecursiveElementWalkingVisitor() {
                            @Override public void visitElement(PsiElement e) {
                                issues.clear();
                                visitor.visit(e);
                                for (int i=0; i<issues.size(); ++i) results.add(issues.get(i));
                                super.visitElement(e);
                            }
                        }));
                    }
                })), new DaemonProgressIndicator());
        var lazy = HighlightInfo.class.getDeclaredMethod("computeQuickFixesSynchronously", PsiFile.class, Document.class);
        lazy.setAccessible(true);
        var app = ApplicationManager.getApplication();
        Editor[] holder = new Editor[1];
        app.invokeAndWait(() -> holder[0] = EditorFactory.getInstance().createEditor(document, project));
        var editor = holder[0];
        // Some unresolved reference actions are contributed by a separate
        // provider, independently of the compiler's registered quick fixes.
        Set<String> references = new LinkedHashSet<>();
        for (var info : results) {
            if (!info.getSeverity().equals(com.intellij.lang.annotation.HighlightSeverity.ERROR)) continue;
            int start = info.getStartOffset();
            int line = document.getLineNumber(start) + 1;
            app.invokeAndWait(() -> editor.getCaretModel().moveToOffset(start));
            ReadAction.run(() -> {
                var ref = file.findReferenceAt(start);
                if (ref != null && ref.resolve() == null) {
                    com.intellij.codeInsight.quickfix.UnresolvedReferenceQuickFixProvider.registerReferenceFixes(ref,
                            new com.intellij.codeInsight.daemon.QuickFixActionRegistrar() {
                        @Override public void register(com.intellij.codeInsight.intention.IntentionAction action) {
                            if (action.isAvailable(project, editor, file)) {
                                var title = action.getText();
                                if (title.startsWith("Create ") || title.startsWith("Import ")) {
                                    references.add("repair\t" + line + "\t" + title);
                                }
                            }
                        }
                        @Override public void register(TextRange range, com.intellij.codeInsight.intention.IntentionAction action, com.intellij.codeInsight.daemon.HighlightDisplayKey key) {
                            register(action);
                        }
                    });
                }
            });
            if (info.hasLazyQuickFixes()) ReadAction.run(() -> lazy.invoke(info, file, document));
            ReadAction.run(() -> info.findRegisteredQuickFix((desc, range) -> {
                var action = desc.getAction();
                if (action.isAvailable(project, editor, file)) out.add("repair\t" + line + "\t" + action.getText());
                return null;
            }));
        }
        references.removeAll(out);
        out.addAll(references);
        app.invokeAndWait(() -> EditorFactory.getInstance().releaseEditor(editor));
    }

    private static void inspections(List<String> out, Project project, PsiFile file) {
        var profile = InspectionProjectProfileManager.getInstance(project).getCurrentProfile();
        var tools = new ArrayList<LocalInspectionToolWrapper>();
        for (String name : List.of("StringEquality","ArrayEquals","SizeReplaceableByIsEmpty",
                                   "OptionalGetWithoutIsPresent","DataFlowIssue","AutoCloseableResource")) {
            var tool = profile.getInspectionTool(name, project);
            if (tool instanceof LocalInspectionToolWrapper local) tools.add(local);
        }
        var issues = InspectionEngine.inspectEx(tools, file, InspectionManager.getInstance(project), true,
                                               ProgressManager.getInstance().getProgressIndicator());
        var document = PsiDocumentManager.getInstance(project).getDocument(file);
        for (var entry : issues.entrySet()) {
            for (ProblemDescriptor problem : entry.getValue()) {
                var fixes = problem.getFixes();
                var line = document.getLineNumber(problem.getPsiElement().getTextOffset()) + 1;
                if (fixes == null) continue;
                for (var fix : fixes) out.add("fix\t" + entry.getKey() + "\t" + line + "\t" + fix.getName());
            }
        }
    }
}
