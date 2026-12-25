package sample;

import java.util.function.IntFunction;
import java.util.function.IntToLongFunction;

public class ParameterEffects {
    static int calls;
    static String trace = "";
    private int result;
    static int next() { trace += "x"; return ++calls; }
    static ParameterEffects factory() { trace += "f"; return new ParameterEffects(1); }
    // ParameterEffects|initial|x + x
    ParameterEffects(int x) { result = x + x; }
    // wide|area|x*x
    static long wide(long x) { return x*x; }
    // product|times|x*y
    int product(int x, int y) { return x*y + x; }
    // load|twice|a+a
    static int load(int a, int b) { return a+a+b; }
    // subtract|difference|v-v
    static int subtract(int v) { return v-v; }
    // limit|floor|-2147483648
    static int limit() { return -2147483648; }
    // text|label|"a" + "b"
    static String text() { return "a" + "b"; }
    // member|square|x * x
    long member(long x) { return x * x; }
    // bounded|offset|7
    static int bounded(int k, int... ns) { return k + ns.length + 7; }

    /** @see #wide(long) */
    public static void main(String[] args) {
        IntFunction<ParameterEffects> create = ParameterEffects::new;
        assert create.apply(12).result == 24;
        int n = 50000;
        assert wide(n) == 2500000000L && wide(50000) == 2500000000L;
        IntToLongFunction ref = ParameterEffects::wide;
        assert ref.applyAsLong(n) == 2500000000L;
        IntToLongFunction bound = factory()::member;
        assert trace.equals("f") && bound.applyAsLong(n) == 2500000000L;
        int actual = factory().product(next(), next());
        assert trace.equals("ffxx") && actual == 3 && calls == 2;
        int i = 5;
        int read = load(i, i++);
        assert read == 15 && i == 6;
        Integer missing = null;
        try {
            int value = load(missing, next());
            throw new AssertionError(value);
        } catch (NullPointerException expected) { assert calls == 2; }
        assert subtract(-3) == 0;
        assert limit() == Integer.MIN_VALUE;
        assert text() == "ab";
        assert bounded(1) == 8 && bounded(2, 1, 2, 3) == 12 && bounded(3, new int[2]) == 12;
    }
}
