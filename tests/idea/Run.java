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
        var serialized = new java.io.ByteArrayOutputStream();
        try (var writer = new java.io.ObjectOutputStream(serialized)) {
            writer.writeObject(new Serialization("unsaved 🎟"));
        }
        try (var reader = new java.io.ObjectInputStream(new java.io.ByteArrayInputStream(serialized.toByteArray()))) {
            assert ((Serialization) reader.readObject()).value().equals("unsaved 🎟");
        }
        assert java.io.ObjectStreamClass.lookup(Serialization.class).getSerialVersionUID() == 1;
        assert java.io.ObjectStreamClass.lookup(Serialization.Kind.class).getSerialVersionUID() == 4;
        assert java.io.ObjectStreamClass.lookup(Serialization.Data.class).getSerialVersionUID() == 5;
        assert java.io.ObjectStreamClass.lookup(Serialization.Compound.class).getSerialVersionUID() == 1;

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
            Calls originalCalls = new Calls();
            assert originalCalls.absent() == null && originalCalls.field == null;
            assert !originalCalls.contains(List.of(1L));
            assert originalCalls.dot("abc.def").isEmpty();
            try {
                originalCalls.unsafe(null);
                throw new AssertionError("Optional.of(null) should throw");
            } catch (NullPointerException expected) {}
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
        Calls calls = new Calls();
        assert calls.absent().isEmpty() && calls.missingInt().isEmpty();
        assert calls.missingLong().isEmpty() && calls.missingDouble().isEmpty();
        assert calls.choose(true).orElseThrow().equals("x") && calls.choose(false).isEmpty();
        assert calls.field.isEmpty() && calls.value().isEmpty();
        calls.field = Optional.of("x");
        calls.change();
        assert calls.field.isEmpty();
        calls.pass();
        assert calls.nonNull("value").orElseThrow().equals("value");
        assert calls.empty().isEmpty() && calls.failure().isEmpty() && calls.nullAlias().isEmpty();
        assert calls.number(42).orElseThrow() == 42 && calls.unsafe(null).isEmpty();
        assert calls.unsafe("abc").orElseThrow().equals("abc") && calls.branch(null).isEmpty();
        assert calls.concat(new int[]{1,2}).equals("items=[1, 2]");
        assert calls.concat2(new String[][]{{"a"},{"b"}}).equals("[[a], [b]] items");
        assert calls.explicit(new long[]{3}).equals("[3]");
        assert calls.convert(new Integer[]{1,null}).equals("[1, null]");
        assert calls.append(new int[]{3,1}).equals("[3, 1]");
        assert calls.join("x",new int[]{4}).equals("x[4]");
        assert calls.hash(new byte[]{1,2}) == Arrays.hashCode(new byte[]{1,2});
        assert calls.charsRaw(new char[]{'a','b'}).equals("[a, b]");
        assert calls.chars(new char[]{'a','b'}).equals("ab");
        assert calls.contains(List.of(1L)) && !calls.contains(List.of(2L));
        assert calls.dot("abc.def").equals("abcdef") && calls.split("abc.def").equals("abc/def");
        assert calls.nested("A.B.C").equals("a/b/c");
        assert calls.wrongSearch(new String[]{"2","4"}) == 1;
        assert calls.searchRange(new Long[]{1L,2L,3L}) == 1;
        String[] names = new String[2];
        calls.wrongFill(names);
        assert Arrays.equals(names, new String[]{"1","1"});
        Long[] numbers = new Long[3];
        calls.range(numbers);
        assert Arrays.equals(numbers, new Long[]{1L,1L,1L});
        calls.ignored("bad");
        assert !calls.checked(List.of("a"), 1) && calls.checked(List.of("a"), "a");
        var log = new java.io.ByteArrayOutputStream();
        var console = System.out;
        try (var capture = new java.io.PrintStream(log)) {
            System.setOut(capture);
            calls.log(new int[]{1,2});
            calls.print(new char[]{'a','b'});
            calls.assign("  hello  ");
        } finally {
            System.setOut(console);
        }
        assert log.toString().lines().toList().equals(List.of("[1, 2]", "ab", "hello"));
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
