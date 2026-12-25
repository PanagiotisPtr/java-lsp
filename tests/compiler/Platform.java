// Independent compiler oracle. Only run by tests/tools/releases.py.
import com.sun.source.util.JavacTask;
import java.net.URI;
import java.util.*;
import javax.lang.model.element.*;
import javax.lang.model.type.*;
import javax.lang.model.util.*;
import javax.tools.*;

public class Platform {
    static String erased(TypeMirror t, Types types, Elements elements) {
        t = types.erasure(t);
        if (t.getKind() == TypeKind.ARRAY)
            return erased(((ArrayType)t).getComponentType(), types, elements) + "[]";
        if (t.getKind() == TypeKind.DECLARED)
            return elements.getBinaryName((TypeElement)types.asElement(t)).toString();
        return t.toString();
    }

    public static void main(String[] args) throws Exception {
        JavaCompiler compiler = ToolProvider.getSystemJavaCompiler();
        JavaFileObject source = new SimpleJavaFileObject(URI.create("string:///Probe.java"), JavaFileObject.Kind.SOURCE) {
            public CharSequence getCharContent(boolean ignoreErrors) { return "class Probe {}"; }
        };
        for (String release : args[0].split(",")) {
            List<String> options = new ArrayList<>(Arrays.asList("-proc:none", "-Xlint:-options"));
            if (!release.equals("native")) options.addAll(Arrays.asList("--release", release));
            try (StandardJavaFileManager files = compiler.getStandardFileManager(null, null, null)) {
                JavacTask task = (JavacTask) compiler.getTask(null, files, null, options, null, Arrays.asList(source));
                task.parse();
                task.analyze();
                Elements elements = task.getElements();
                Types types = task.getTypes();
                for (int i = 1; i < args.length; i++) {
                    TypeElement owner = elements.getTypeElement(args[i].replace('$', '.'));
                    if (owner == null) continue;
                    System.out.println(release + "\t" + args[i]);
                    for (Element member : elements.getAllMembers(owner)) {
                        if (member.getKind() != ElementKind.METHOD || !member.getModifiers().contains(Modifier.PUBLIC))
                            continue;
                        ExecutableElement method = (ExecutableElement)member;
                        List<String> params = new ArrayList<>();
                        for (VariableElement p : method.getParameters()) params.add(erased(p.asType(), types, elements));
                        String signature = method.getSimpleName() + "(" + String.join(",",params) + "):" +
                            erased(method.getReturnType(), types, elements);
                        System.out.println(release + "\t" + args[i] + "\t" + signature);
                    }
                }
            }
        }
    }
}
