// Test-only differential oracle. Java 8 source so we can use each JDK's compiler.
import com.sun.source.tree.*;
import com.sun.source.util.*;
import java.io.*;
import java.util.*;
import javax.lang.model.element.*;
import javax.lang.model.type.*;
import javax.lang.model.util.*;
import javax.tools.*;

public class Bindings extends TreePathScanner<Void, Void> {
    final Map<Element, String> destinations;
    static boolean symbols, calls;
    final BitSet seen = new BitSet();
    final Trees trees;
    final Types types;
    final Elements elements;
    final String source;
    final CompilationUnitTree unit;
    Bindings(JavacTask task, CompilationUnitTree unit, Map<Element, String> destinations) throws IOException {
        this.destinations = destinations;
        this.trees = Trees.instance(task);
        this.types = task.getTypes();
        this.elements = task.getElements();
        this.unit = unit;
        this.source = unit.getSourceFile().getCharContent(true).toString();
    }

    private String descriptor(TypeMirror type) {
        TypeMirror t = types.erasure(type);
        switch (t.getKind()) {
            case ARRAY: return "[" + descriptor(((ArrayType)t).getComponentType());
            case DECLARED:
                String binary = elements.getBinaryName((TypeElement)types.asElement(t)).toString();
                return "L" + binary.replace('.', '/') + ";";
            case VOID: return "V";
            case BOOLEAN: return "Z";
            case BYTE: return "B";
            case CHAR: return "C";
            case SHORT: return "S";
            case INT: return "I";
            case LONG: return "J";
            case DOUBLE: return "D";
            case FLOAT: return "F";
            default: throw new IllegalStateException(t.toString());
        }
    }

    // A non-static member class in a dependency has an additional
    // enclosing-instance parameter in its binary descriptor. Source
    // symbols have no such parameter until javac's lowering phase.
    private String enclosingParameter(ExecutableElement method) {
        if (method.getKind() == ElementKind.CONSTRUCTOR) {
            TypeElement c = (TypeElement)method.getEnclosingElement();
            if (c.getEnclosingElement() instanceof TypeElement && c.getNestingKind() == NestingKind.MEMBER && !c.getModifiers().contains(Modifier.STATIC)
                    && trees.getPath(c) == null) return descriptor(c.getEnclosingElement().asType());
        }
        return "";
    }

    private String destination(Element method) {
        TreePath path = trees.getPath(method);
        if (path == null || !(path.getLeaf() instanceof MethodTree)) return "-";
        MethodTree declaration = (MethodTree)path.getLeaf();
        CompilationUnitTree file = path.getCompilationUnit();
        SourcePositions spans = trees.getSourcePositions();
        if (spans.getEndPosition(file, declaration) < 0) return "-"; // Implicit constructor.
        Tree result = declaration.getReturnType();
        int start = (int)(result == null ? spans.getStartPosition(file, declaration)
                : spans.getEndPosition(file, result));
        int end = (int)spans.getEndPosition(file, declaration);
        String name = (result == null ? method.getEnclosingElement() : method).getSimpleName().toString();
        String text;
        try {
            text = file.getSourceFile().getCharContent(true).subSequence(start, end).toString();
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        java.util.regex.Matcher m = java.util.regex.Pattern.compile(java.util.regex.Pattern.quote(name)
                + "\\s*(?:\\(|\\{)").matcher(text);
        if (!m.find()) throw new IllegalStateException(name + " at " + file.getSourceFile() + ": " + text);
        return file.getSourceFile().getName() + ":" + (start + m.start());
    }

    // The positions exposed by javac are tree spans, not identifier
    // spans. Locate declaration names in the original UTF-16 source.
    private String declaredAt(Element el) {
        TreePath path = trees.getPath(el);
        if (path == null) return "-";
        CompilationUnitTree file = path.getCompilationUnit();
        Tree tree = path.getLeaf();
        SourcePositions spans = trees.getSourcePositions();
        int start = (int)spans.getStartPosition(file, tree);
        int end = (int)spans.getEndPosition(file, tree);
        if (start < 0 || end < start) return "-";
        String name = el.getSimpleName().toString();
        String type = "";
        boolean last = false;
        if (tree instanceof ClassTree) {
            type = "(?:class|interface|enum|record)\\s+";
        } else if (tree instanceof VariableTree) {
            VariableTree decl = (VariableTree)tree;
            Tree init = decl.getInitializer();
            if (init != null) {
                int pos = (int)spans.getStartPosition(file, init);
                if (pos > start && pos < end) end = pos;
            }
            last = el.getKind() != ElementKind.ENUM_CONSTANT;
        } else if (!(tree instanceof TypeParameterTree)) {
            return "-";
        }
        String text;
        try {
            text = file.getSourceFile().getCharContent(true).subSequence(start, end).toString();
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        String word = "(?<![\\p{javaJavaIdentifierPart}])(" +
            java.util.regex.Pattern.quote(name) + ")(?![\\p{javaJavaIdentifierPart}])";
        java.util.regex.Matcher m = java.util.regex.Pattern.compile(type + word).matcher(text);
        int found = -1;
        while (m.find()) {
            found = m.start(1);
            if (!last) break;
        }
        if (found < 0) throw new IllegalStateException(name + " at " + file.getSourceFile() + ": " + text);
        return file.getSourceFile().getName() + ":" + (start + found);
    }

    private int token(Tree t, String name) {
        SourcePositions spans = trees.getSourcePositions();
        int end = (int)spans.getEndPosition(unit, t);
        int start = (int)spans.getStartPosition(unit, t);
        int i = end - name.length();
        return i >= 0 && start >= 0 && i >= start && source.startsWith(name, i) ? i : -1;
    }

    public Void visitNewClass(NewClassTree tree, Void v) {
        if (symbols) {
            Tree head = tree.getIdentifier();
            while (head instanceof ParameterizedTypeTree || head instanceof AnnotatedTypeTree) {
                head = head instanceof AnnotatedTypeTree ? ((AnnotatedTypeTree)head).getUnderlyingType()
                    : ((ParameterizedTypeTree)head).getType();
            }
            Element el = trees.getElement(getCurrentPath());
            // The anonymous constructor and its extends/implements
            // clause are synthesized by javac at the same offset. Target
            // the constructor it delegates to, or the interface type.
            if (tree.getClassBody() != null && el != null) {
                TreePath impl = trees.getPath(el);
                if (impl != null && impl.getLeaf() instanceof MethodTree) {
                    BlockTree body = ((MethodTree)impl.getLeaf()).getBody();
                    StatementTree first = body.getStatements().get(0);
                    if (first instanceof ExpressionStatementTree) {
                        Tree call = ((ExpressionStatementTree)first).getExpression();
                        el = trees.getElement(TreePath.getPath(impl, call));
                    }
                }
            }
            if (el instanceof ExecutableElement && el.getEnclosingElement() instanceof TypeElement) {
                ExecutableElement method = (ExecutableElement)el;
                TypeElement cls = (TypeElement)el.getEnclosingElement();
                int offset = token(head, cls.getSimpleName().toString());
                if (offset >= 0 && !seen.get(offset)) {
                    seen.set(offset);
                    String dest = destinations.computeIfAbsent(method, this::destination);
                    if (dest.equals("-")) dest = destinations.computeIfAbsent(cls, this::declaredAt);
                    StringJoiner params = new StringJoiner("", "(", ")V");
                    params.add(enclosingParameter(method));
                    for (VariableElement p : method.getParameters()) params.add(descriptor(p.asType()));
                    System.out.println("constructor\t" + offset + "\t" + elements.getBinaryName(cls)
                        + "\t<init>\t" + params + "\t" + trees.getTypeMirror(getCurrentPath()) + "\t-\t" + dest);
                }
            }
        }
        return super.visitNewClass(tree,v);
    }

    private void symbol(Tree tree, String name) {
        if (!symbols || name.equals("this") || name.equals("super") || name.equals("class")) return;
        int offset = token(tree,name);
        if (offset < 0 || seen.get(offset)) return;
        Element el = trees.getElement(getCurrentPath());
        if (el == null) return;
        String kind, owner = "-", desc = "-", value;
        if (el instanceof TypeElement) {
            kind = "type";
            value = elements.getBinaryName((TypeElement)el).toString();
        } else if (el instanceof TypeParameterElement) {
            kind = "parameter";
            value = el.getSimpleName().toString();
        } else if (el instanceof VariableElement) {
            TypeMirror t = trees.getTypeMirror(getCurrentPath());
            if (t == null || t.getKind() == TypeKind.NONE) return;
            value = t.toString();
            if (el.getEnclosingElement() instanceof TypeElement) {
                kind = "field";
                owner = elements.getBinaryName((TypeElement)el.getEnclosingElement()).toString();
                desc = descriptor(el.asType());
            } else {
                kind = "local";
            }
        } else return;
        seen.set(offset);
        String dest = destinations.computeIfAbsent(el, this::declaredAt);
        System.out.println(kind + "\t" + offset + "\t" + owner + "\t" + name + "\t" + desc +
            "\t" + value + "\t-\t" + dest);
    }

    public Void visitIdentifier(IdentifierTree tree, Void v) {
        symbol(tree,tree.getName().toString());
        return super.visitIdentifier(tree,v);
    }

    public Void visitMemberSelect(MemberSelectTree tree, Void v) {
        symbol(tree,tree.getIdentifier().toString());
        return super.visitMemberSelect(tree,v);
    }

    private void emit(Tree tree, String name, boolean ref) {
        Element el = trees.getElement(getCurrentPath());
        int end = (int)trees.getSourcePositions().getEndPosition(unit, tree);
        if (end < 0 || !(el instanceof ExecutableElement)) return;
        int offset = source.lastIndexOf(name, end-1);
        if (offset < 0) throw new IllegalStateException(name);
        ExecutableElement method = (ExecutableElement)el;
        StringBuilder d = new StringBuilder("(").append(enclosingParameter(method));
        for (VariableElement p : method.getParameters()) d.append(descriptor(p.asType()));
        d.append(")").append(descriptor(method.getReturnType()));
        String owner = elements.getBinaryName((TypeElement)el.getEnclosingElement()).toString();
        String symbol = method.getSimpleName().toString();
        // javac represents array members under the pseudo-class Array.
        // Query the actual receiver so clone/new must match the array kind.
        if (owner.equals("Array")) {
            TypeMirror receiver = null;
            if (tree instanceof MemberSelectTree) {
                receiver = trees.getTypeMirror(TreePath.getPath(unit, ((MemberSelectTree) tree).getExpression()));
            } else if (tree instanceof MemberReferenceTree) {
                receiver = trees.getTypeMirror(TreePath.getPath(unit, ((MemberReferenceTree) tree).getQualifierExpression()));
            }
            if (receiver != null && receiver.getKind() == TypeKind.ARRAY) {
                owner = descriptor(receiver).replace('/', '.');
                if (symbol.equals("<init>")) symbol = "new";
            }
        }
        System.out.println("call\t" + offset + "\t" + owner + "\t" + symbol + "\t" + d +
            "\t" + (ref ? "-" : trees.getTypeMirror(getCurrentPath()).toString()) + extra(method, tree, ref));
    }

    private String extra(ExecutableElement method, Tree tree, boolean ref) {
        StringJoiner params = new StringJoiner("|");
        if (!ref) {
            ExecutableType select = (ExecutableType)trees.getTypeMirror(new TreePath(getCurrentPath(), tree));
            for (TypeMirror type : select.getParameterTypes()) params.add(type.toString());
        }
        return "\t" + (ref ? "-" : params.toString()) + "\t" + destinations.computeIfAbsent(method, this::destination);
    }

    public Void visitMethodInvocation(MethodInvocationTree tree, Void ignored) {
        ExpressionTree select = tree.getMethodSelect();
        String name = select instanceof MemberSelectTree
            ? ((MemberSelectTree)select).getIdentifier().toString() : select.toString();
        if (calls) emit(select, name, false);
        return super.visitMethodInvocation(tree, ignored);
    }

    public Void visitMemberReference(MemberReferenceTree tree, Void ignored) {
        if (calls) emit(tree, tree.getMode()==MemberReferenceTree.ReferenceMode.NEW?"new":tree.getName().toString(), true);
        return super.visitMemberReference(tree, ignored);
    }

    public static void main(String[] args) throws Exception {
        JavaCompiler compiler = ToolProvider.getSystemJavaCompiler();
        calls = !args[0].equals("--symbols");
        symbols = !args[0].equals("--project");
        boolean project = !calls || !symbols;
        for (int i=project ? 1 : 0; i<args.length; i+=2) {
            if (!project) System.out.println("file\t" + args[i+1]);
            List<String> options = new ArrayList<>(Arrays.asList("-proc:none","-Xlint:-options"));
            if (!args[i].equals("native")) options.addAll(Arrays.asList("--release", args[i]));
            DiagnosticCollector<JavaFileObject> collector = new DiagnosticCollector<>();
            try (StandardJavaFileManager files = compiler.getStandardFileManager(collector, null, null)) {
                Iterable<? extends JavaFileObject> sources;
                if (project) {
                    options.addAll(Arrays.asList("-classpath", args[i+1], "-encoding", "UTF-8"));
                    sources = files.getJavaFileObjectsFromStrings(java.nio.file.Files.readAllLines(java.nio.file.Paths.get(args[i+2])));
                } else {
                    sources = files.getJavaFileObjects(new File(args[i+1]));
                }
                JavacTask task = (JavacTask) compiler.getTask(null, files, collector, options, null, sources);
                Iterable<? extends CompilationUnitTree> units = task.parse();
                task.analyze();
                boolean errors = false;
                for (Diagnostic<?> d : collector.getDiagnostics()) {
                    if (d.getKind()==Diagnostic.Kind.ERROR) {
                        System.out.println("error\t" + d.getLineNumber() + "\t" + d.getCode());
                        if (project) System.err.println(d);
                        errors = true;
                    }
                }
                Map<Element, String> destinations = new HashMap<>();
                if (!errors) for (CompilationUnitTree unit : units) {
                    if (project) System.out.println("file\t" + unit.getSourceFile().getName());
                    new Bindings(task,unit,destinations).scan(unit,null);
                }
                if (project) {
                    if (errors) throw new IllegalStateException("Cannot check a project with compiler errors");
                    break;
                }
            }
        }
    }
}
