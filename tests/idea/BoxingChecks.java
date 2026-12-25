package sample;

import java.util.ArrayList;
import java.util.Arrays;

public final class BoxingChecks {
    private static void nullCheck(Runnable r) {
        try {
            r.run();
            throw new AssertionError("Null unboxing disappeared");
        } catch (NullPointerException expected) {
            // The caller must still see the exception.
        }
    }

    public static void main(String[] args) {
        assert Boxing.field.equals(1234) && Boxing.initial == 7;
        assert Boxing.truth() == Boolean.TRUE && Boxing.falsity() == Boolean.FALSE;
        assert Boxing.parsed("TrUe") && !Boxing.parsed(null);
        assert Boxing.parse("1234") == 1234;
        try {
            Boxing.parse("oops");
            throw new AssertionError("Invalid input accepted");
        } catch (NumberFormatException expected) { }
        for (int i : new int[]{Integer.MIN_VALUE, -1, 0, 1, 128, 54321, Integer.MAX_VALUE}) {
            assert Boxing.box(i).equals(i) && Boxing.upcast(i).equals(i);
            assert Boxing.widen(i) == i && Boxing.wide(i) == i;
            assert Boxing.wider(i).equals((long) i);
            assert Boxing.unbox(i) == i && Boxing.chained(i) == i;
            assert Boxing.from(i) == i && Boxing.or(i) == i;
            assert Boxing.lambda().apply(i).equals(i) && Boxing.asInt().applyAsInt(i) == i;
            assert Boxing.optional(i).get().equals(i);
            assert Boxing.plus(i) == i + 1 && Boxing.negate(i) == -i;
            assert Boxing.math(i, 3) == (i + 3) * 2 && Boxing.text(i, 3).equals("x=" + (i + 3));
            assert Boxing.zero(i) == (i == 0) && Boxing.both(i, i);
            assert Boxing.calls(i, 8) == 2 + 1 + i + 8 + i;
        }
        assert Boxing.or(null) == 2 && Boxing.test(null, true) && !Boxing.test(false, true);
        assert !Boxing.conjunction(false, null) && Boxing.conjunction(true, true);
        assert Boxing.character('\u20ac') == '\u20ac' && Boxing.flag(false).equals("off");
        assert Boxing.otherwise(false, null, 7) == 7 && Boxing.length(5) == 5;
        assert Boxing.branch(false, 1, null) == null;
        assert Boxing.format(3, 5.0, 8).equals("3 5.0 8");
        assert Boxing.fake(new Boxing.Fake()) == 42 && Boxing.fake(3) == 3;
        assert new Boxing(21L).start == 21;
        int[] array = {1, 2, 3};
        Integer[] boxed = {4, 5, 6};
        ArrayList<Integer> list = new ArrayList<>(Arrays.asList(3, 2, 1));
        Boxing.use(array, boxed, list, 1);
        assert array[1] == 1 && boxed[1].equals(5) && list.equals(Arrays.asList(3, 1));
        nullCheck(() -> Boxing.unbox(null));
        nullCheck(() -> Boxing.asInt().applyAsInt(null));
        nullCheck(() -> Boxing.object(null));
        nullCheck(() -> Boxing.roundTrip(null));
        nullCheck(() -> Boxing.string(null));
        nullCheck(() -> Boxing.asObject().apply(null));
        nullCheck(() -> Boxing.format(0, null, 3));
        nullCheck(() -> Boxing.format(0, 1.5, null));
        nullCheck(() -> Boxing.conjunction(true, null));
        nullCheck(() -> Boxing.otherwise(true, null, 7));
    }
}
