// Test-only oracle for references inside documentation, including overloads.
import com.sun.source.doctree.ReferenceTree;
import com.sun.source.util.*;
import javax.lang.model.element.*;
import javax.tools.ToolProvider;
import java.util.*;
import java.util.stream.Collectors;

public class DocLinks {
    public static void main(String[] args) throws Exception {
        var compiler = ToolProvider.getSystemJavaCompiler();
        try (var files = compiler.getStandardFileManager(null, null, null)) {
            var task = (JavacTask) compiler.getTask(null, files, null,
                List.of("-proc:none", "--release", args[0]), null,
                files.getJavaFileObjectsFromStrings(List.of(args).subList(1, args.length)));
            var first = task.parse().iterator().next();
            var roots = task.analyze();
            var positions = new Bindings(task, first, new HashMap<>());
            var seen = new HashSet<String>();
            var docs = DocTrees.instance(task);
            var types = task.getTypes();
            var elements = task.getElements();
            var visitor = new DocTreePathScanner<Void,Void>() {
                void inspect(Element e) {
                    var doc = docs.getDocCommentTree(e);
                    if (doc != null) scan(new DocTreePath(docs.getPath(e), doc), null);
                    e.getEnclosedElements().forEach(this::inspect);
                }

                @Override public Void visitReference(ReferenceTree ref, Void ignored) {
                    var path = getCurrentPath();
                    var unit = path.getTreePath().getCompilationUnit();
                    long start = docs.getSourcePositions().getStartPosition(unit, path.getDocComment(), ref);
                    if (!seen.add(unit.getSourceFile().getName() + ":" + start)) return null;
                    var target = docs.getElement(path);
                    var enclosing = target;
                    while (enclosing != null && !(enclosing instanceof TypeElement)) {
                        enclosing = enclosing.getEnclosingElement();
                    }
                    if (enclosing == null) {
                        if (Boolean.getBoolean("skipUnresolved")) return null;
                        throw new AssertionError(ref);
                    }
                    var owner = (TypeElement) enclosing;
                    String params = target instanceof ExecutableElement
                        ? ((ExecutableElement) target).getParameters().stream()
                            .map(p -> types.erasure(p.asType()).toString()).collect(Collectors.joining(","))
                        : "-";
                    String dest = target instanceof ExecutableElement
                        ? positions.destination(target) : positions.declaredAt(target);
                    System.out.printf("%s\t%d\t%s\t%s\t%s\t%s\t%s%n",
                        unit.getSourceFile().getName(), start, ref.getSignature(), elements.getBinaryName(owner),
                        target == owner ? "-" : target instanceof TypeParameterElement ? "@" : target.getSimpleName(),
                        params, dest);
                    return null;
                }
            };
            roots.forEach(visitor::inspect);
        }
    }
}
