package checks;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashSet;
import org.eclipse.core.resources.*;
import org.eclipse.core.runtime.IPath;
import org.eclipse.equinox.app.IApplication;
import org.eclipse.equinox.app.IApplicationContext;
import org.eclipse.jdt.core.IJavaModelMarker;
import org.eclipse.jdt.launching.JavaRuntime;
import org.eclipse.jdt.core.compiler.IProblem;

/** Run the actual Eclipse Java builder and record which field types it accepts. */
public class EclipseProjects implements IApplication {
    public void stop() {}

    public Object start(IApplicationContext context) throws Exception {
        Path root = Path.of(System.getProperty("checks.root"));
        IWorkspace workspace = ResourcesPlugin.getWorkspace();
        IWorkspaceDescription settings = workspace.getDescription();
        settings.setAutoBuilding(false);
        workspace.setDescription(settings);
        var vms = JavaRuntime.getVMInstallType("org.eclipse.jdt.internal.debug.ui.launcher.StandardVMType");
        var jdk = vms.createVMInstall("checks");
        jdk.setInstallLocation(new java.io.File(System.getProperty("java.home")));
        jdk.setName("JDK checks");
        JavaRuntime.setDefaultVMInstall(jdk, null);
        IWorkspaceRoot projects = workspace.getRoot();
        try (var dirs = Files.list(root)) {
            for (Path dir : dirs.sorted().toList()) {
                Path file = dir.resolve(".project");
                if (!Files.isRegularFile(file)) continue;
                var desc = workspace.loadProjectDescription(IPath.fromOSString(file.toString()));
                desc.setLocationURI(dir.toUri());
                IProject project = projects.getProject(desc.getName());
                project.create(desc, null);
                project.open(null);
            }
        }
        workspace.build(IncrementalProjectBuilder.FULL_BUILD, null);
        var missing = new HashSet<String>();
        for (var marker : projects.findMarkers(IMarker.PROBLEM, true, IResource.DEPTH_INFINITE)) {
            if (marker.getAttribute(IMarker.SEVERITY, 0) != IMarker.SEVERITY_ERROR) continue;
            var file = root.relativize(marker.getResource().getLocation().toFile().toPath());
            int line = marker.getAttribute(IMarker.LINE_NUMBER, -1);
            if (!file.toString().contains("/probe/") || line < 3
                    || marker.getAttribute(IJavaModelMarker.ID, -1) != IProblem.UndefinedType) {
                throw new AssertionError(file + " " + marker.getAttribute(IMarker.MESSAGE));
            }
            missing.add(file + ":" + line);
        }
        var rows = new ArrayList<String>();
        for (String file : Files.readAllLines(root.resolve("module-checks.txt"))) {
            var code = Files.readAllLines(root.resolve(file));
            var found = new ArrayList<String>();
            for (int i = 2; i < code.size() - 1; i++) {
                if (!missing.remove(file + ":" + (i + 1))) {
                    String type = code.get(i).strip().split(" ")[0];
                    found.add(type.substring(type.lastIndexOf('.') + 1));
                }
            }
            rows.add(file + "\t" + String.join(" ", found));
        }
        if (!missing.isEmpty()) throw new AssertionError(missing);
        Files.write(root.resolve("resolutions.tsv"), rows);
        workspace.save(true, null);
        return EXIT_OK;
    }
}
