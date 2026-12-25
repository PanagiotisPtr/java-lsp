package sample;

import java.nio.file.*;
import java.util.*;

public final class Run {
    private static void requiresNullCheck(Runnable r) {
        try {
            r.run();
            throw new AssertionError("Null argument accepted");
        } catch (NullPointerException expected) {
            assert expected.getStackTrace()[0].getClassName().equals("java.util.Objects");
        }
    }

    public static void main(String[] args) throws Exception {
        Bounds bounds=new Bounds();
        for (int n : new int[]{Integer.MIN_VALUE, -1, 0, 10, 11, 247, 248, 255, 256, 65537, Integer.MAX_VALUE}) {
            assert bounds.bound(n) == n && bounds.floor(n) == n;
            assert bounds.classify(n) == (n == 247 ? 1 : n >= 248 && n < 256 ? 2 : 0);
            assert bounds.impossible(n) == (n == 0);
            assert bounds.clamp(n) == Math.min(n, 65536);
        }
        assert bounds.reset(30, 2) == -1 && bounds.reset(30, 6) == 6;
        assert bounds.widen(Long.MAX_VALUE) == Integer.MAX_VALUE;
        assert bounds.floor(Long.MIN_VALUE) == Long.MIN_VALUE;
        assert bounds.floor(Long.MAX_VALUE) == Long.MAX_VALUE;
        assert !bounds.fixed() && bounds.dynamic(String.class) && !bounds.dynamic(Object.class);
        assert bounds.index("a.") && !bounds.index("");
        assert !bounds.other("a.", "") && !bounds.substring("s", "");
        if (args.length > 0) {
            Guards original = new Guards();
            original.field = "present";
            try {
                original.calls();
                throw new AssertionError("Expected dereference after field mutation");
            } catch (NullPointerException expected) {
                StackTraceElement site = expected.getStackTrace()[0];
                assert site.getClassName().equals("sample.Guards") && site.getLineNumber() == 87;
            }
            return;
        }
        Checks c = new Checks();
        assert c.nullable("abc") == 3 && c.safe(null) == 0;
        assert c.shortCircuit(null) == false && c.chained(false) == 9;
        requiresNullCheck(() -> c.caller(null));
        assert c.equal(new String("go"), new String("go"));
        assert c.arrays(new int[]{3, 5}, new int[]{3, 5});
        assert c.empty(Collections.emptyList()) && !c.empty(List.of("go"));
        assert c.unsafeOptional(Optional.of("go")).equals("go");
        assert c.safeOptional(Optional.empty()).isEmpty();
        Flow flow = new Flow();
        flow.set("ok");
        assert flow.overwrittenField("ok") == 2;
        assert flow.field() == 2 && flow.guardedField() == 2;
        assert flow.safeThis() == 2 && flow.unsafeThis() == 2;
        assert flow.array(new int[]{3}) == 3 && flow.size(new int[0]) == 0;
        assert flow.unbox(2) == 2 && flow.sum(4) == 6 && flow.safeUnbox(null) == 0;
        flow.iterate(List.of());
        assert flow.lock(flow) == 1 && flow.indirect(null) == 0;
        assert flow.staleAlias("a") == 1 && flow.booleanAlias(null) == 0;
        assert flow.guardedElse(null, false) == -1 && flow.bothBranches(null, false) == 2;
        assert flow.whileExit(null) == 2 && flow.loop("abc") == 0;
        assert flow.doubled("a") == 2 && flow.inLambda("xy") == 2;
        assert flow.reference(" abc ").get().equals("abc");
        assert flow.nullSwitch("ABC") == 1 && flow.caseNull(null) == 0;
        assert flow.contract(null) == -1 && flow.afterContract("x") == 1;
        Guards g = new Guards();
        assert g.length(new int[1]) == 1 && g.element(new int[]{3}) == 3;
        assert !g.flag(true) && g.flag(false) == false && g.test(1);
        assert g.negate(4) == -4 && g.text(null).equals("number=null");
        assert g.value(new String[]{"z"}).equals("z") && g.expect("name") == 4;
        assert g.safe(null) == 0 && g.reverse(null) == 0 && g.saved(null) == 0;
        assert g.validated("ok") == 2 && g.forwarded("arg") == 3;
        requiresNullCheck(() -> flow.sum(null));
        requiresNullCheck(() -> flow.reference(null));
        requiresNullCheck(() -> flow.lock(null));
        requiresNullCheck(() -> flow.nullSwitch(null));
        requiresNullCheck(() -> g.value(new String[]{null}));
        requiresNullCheck(() -> g.forwarded(null));
        requiresNullCheck(() -> g.loopBreak(null));
        g.field = "present";
        requiresNullCheck(g::calls);
        Path p = Files.createTempFile("checks", ".txt");
        try {
            Files.writeString(p, "test");
            for (int i = 0; i < 50; i++) assert c.leaked(p.toFile()) == 't';
            Leaks io = new Leaks();
            for (int i = 0; i < 50; i++) {
                assert io.basic(p) == 't' && io.wrapped(p) == 't';
                assert io.protectedLines(p) == 1 && io.lines(p) == 1;
                io.partial(p, i % 2 == 0);
                io.early(p, i % 2 == 0);
                assert io.conditional(p, p, i % 2 == 0) == 't';
                io.consumed(p);
                io.finallyCloses(p);
            }
            try (var stream = io.returned(p)) {
                assert stream.toList().equals(List.of("test"));
            }
            try (var input = io.alias(p)) {
                assert input.read() == 't';
            }
            Path root = Files.createTempDirectory("walk");
            try {
                assert io.children(root).isEmpty();
                var out = System.out;
                var bytes = new java.io.ByteArrayOutputStream();
                try (var capture = new java.io.PrintStream(bytes)) {
                    System.setOut(capture);
                    io.scanner(p);
                    io.walk(root);
                } finally {
                    System.setOut(out);
                }
                assert bytes.toString().lines().toList().equals(List.of("test", root.toString()));
            } finally {
                Files.delete(root);
            }
        } finally {
            Files.delete(p);
        }
        System.out.println("OK");
    }
}
