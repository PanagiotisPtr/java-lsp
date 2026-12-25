package sample;

import java.util.List;
import java.util.Optional;
import java.util.function.Function;
import java.util.function.IntFunction;
import java.util.function.ToIntFunction;

class Boxing {
    static Integer field = Integer.valueOf(1234);
    static int initial = Integer.valueOf(7).intValue();
    final long start;
    Boxing(Long value) { this.start = value.longValue(); }

    static Integer box(int i) { return Integer.valueOf(i); }
    static Object upcast(int i) { return Integer.valueOf(i); }
    static long widen(int i) { return Integer.valueOf(i); }
    static long wide(int i) { return Long.valueOf(i); }
    static Long wider(int i) { return Long.valueOf(i); }
    static int unbox(Integer i) { return i.intValue(); }
    static Object object(Integer i) { return i.intValue(); }
    static Integer roundTrip(Integer i) { return i.intValue(); }
    static Integer again(Integer i) { return Integer.valueOf(i); }
    static int numeric(Number value) { return value.intValue(); }
    static long cast(Integer i) { return i.longValue(); }
    static int parse(String value) { return Integer.valueOf(value); }
    static boolean parsed(String value) { return Boolean.valueOf(value); }
    static char character(Character c) { return c.charValue(); }
    static Boolean truth() { return Boolean.valueOf(true); }
    static Boolean falsity() { return Boolean.valueOf(false); }

    static int get(int i) { return 1; }
    static int get(Integer i) { return 2; }
    static long numeric(long i) { return 3; }
    static int only(int i) { return i; }
    static <T> T id(T t) { return t; }
    static int calls(Integer i, int j) {
        int a = get(Integer.valueOf(j));
        int b = get(i.intValue());
        long c = numeric(i.intValue());
        int d = only(i.intValue());
        int e = only(Integer.valueOf(j));
        Object f = id(Integer.valueOf(j));
        int g = id(i.intValue());
        return a + b + d + e + g;
    }

    static String format(int i, Double d, Integer j) {
        return String.format("%s %s %s", Integer.valueOf(i), d.doubleValue(), j.intValue());
    }
    static String string(Integer x) { return "a" + x.intValue(); }
    static int plus(Integer x) { return 1 + x.intValue(); }
    static int negate(Integer x) { return -x.intValue(); }
    static int math(int i, int j) { return Integer.valueOf(i + j) * 2; }
    static String text(int i, int j) { return "x=" + Integer.valueOf(i + j); }
    static boolean same(Integer x, Integer y) { return x.intValue() == y; }
    static boolean zero(Integer x) { return x.intValue() == 0; }
    static boolean compare(int x, Integer y) { return Integer.valueOf(x) == y; }
    static boolean both(Integer x, Integer y) { return x.intValue() == y.intValue(); }
    static Boolean conjunction(Boolean x, Boolean y) { return x.booleanValue() && y.booleanValue(); }
    static boolean test(Boolean x, boolean y) { return x == null ? y : x.booleanValue(); }
    static Object branch(boolean test, int i, Integer j) { return test ? Integer.valueOf(i) : j; }
    static int otherwise(boolean test, Integer i, int j) { return test ? i.intValue() : j; }
    static String flag(Boolean enabled) { return enabled.booleanValue() ? "on" : "off"; }
    static int length(Integer i) { return new int[i.intValue()].length; }

    static void use(int[] array, Integer[] boxed, List<Integer> list, int i) {
        Integer value = Integer.valueOf(i);
        array[i] = boxed[i].intValue();
        boxed[i] = Integer.valueOf(array[i]);
        list.add(Integer.valueOf(i));
        list.remove(Integer.valueOf(i));
        list.remove(value.intValue());
        array[value.intValue()] = (int) value.intValue();
        int n = (long) value.intValue() > 0 ? 1 : 0;
        var a = Integer.valueOf(i);
        var b = value.intValue();
        Object[] c = { Integer.valueOf(i) };
        int[] d = { value.intValue() };
        Integer.valueOf(i);
        value.intValue();
        thisMethod(/* keep */ Integer.valueOf(/* also keep */ i));
        if (Boolean.valueOf(i > 1)) array[i] = 2;
    }
    static void thisMethod(Object o) {}

    static int from(Object o) { return ((Integer) o).intValue(); }
    static int or(Integer i) { return (i == null ? Integer.valueOf(2) : i).intValue(); }
    static IntFunction<Integer> lambda() { return i -> Integer.valueOf(i); }
    static Function<Integer, Integer> asObject() { return i -> i.intValue(); }
    static ToIntFunction<Integer> asInt() { return i -> i.intValue(); }
    static Optional<Integer> optional(int i) { return Optional.of(Integer.valueOf(i)); }
    static String concat(int i) { return Integer.valueOf(i).toString(); }
    static int chained(int i) { return Integer.valueOf(i).intValue(); }

    @SuppressWarnings({"UnnecessaryBoxing", "UnnecessaryUnboxing"})
    static Integer suppressed(int i) { return Integer.valueOf(i); }

    static class Fake {
        static Integer valueOf(int n) { return n; }
        int intValue() { return 42; }
    }
    static int fake(Fake x) { return x.intValue(); }
    static Integer fake(int n) { return Fake.valueOf(n); }
}
