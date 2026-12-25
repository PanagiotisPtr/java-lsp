package sample;

import java.util.*;

public final class LoopChecks {
    private static final class Trace extends AbstractCollection<Integer> {
        int calls, reads;
        public int size() { return 1; }
        public Iterator<Integer> iterator() {
            calls++;
            return new Iterator<Integer>() {
                boolean ready = true;
                public boolean hasNext() { return ready; }
                public Integer next() {
                    if (!ready) throw new NoSuchElementException();
                    ready = false;
                    reads++;
                    return Loops.fieldCount;
                }
            };
        }
    }

    public static void main(String[] args) {
        int[] values = {2, -3, 5};
        assert Loops.sum(values) == 4 && Loops.sum(new int[0]) == 0;
        assert Loops.squares(values) == 38;
        assert Loops.concat(new String[] {"aa", "", "bb"}).equals("aabb");
        assert Loops.cached(values) == 4;
        assert Loops.matrix(new int[][] {values, {}, {1, 2}}) == 5;
        assert Loops.first(new Integer[] {null, 7, 9}) == 7;
        assert Loops.first(new String[0]) == null;
        assert Loops.conflict(values, 5, 6) == 29;
        assert Loops.at(values) == 0;
        assert Loops.zipped(values, values) == 38;
        assert Loops.copied(values) == 4;
        assert Loops.comments(values) == 4;
        Loops.fieldCount = 0;
        Loops.skip(values);
        assert Loops.fieldCount == 2;
        Loops.update(values);
        assert Arrays.equals(values, new int[] {3, -2, 6});

        List<String> names = new ArrayList<>(Arrays.asList("x", "", "abc"));
        assert Loops.lengths(names) == 4 && Loops.join(names).equals("xabc");
        assert Loops.each(Arrays.asList(1, null, 2)) == 2;
        assert Loops.raw(names).equals("xabc");
        try {
            Loops.raw(Arrays.asList(2, 3));
            throw new AssertionError("cast removed");
        } catch (ClassCastException expected) {}
        assert Loops.wildcard(Arrays.asList(3.75, 4L, 7)) == 14;
        assert Loops.entries(Collections.singletonMap("test", 1)) == 4;
        Loops.remove(names);
        assert names.equals(Arrays.asList("x", "abc"));
        assert Loops.nonIterable(() -> Arrays.asList(2, 3).iterator()) == 5;
        Trace trace = new Trace();
        Loops.fieldCount = 4;
        assert Loops.positive(trace) == 4 && trace.calls == 1 && trace.reads == 1;
        assert Loops.guarded(trace, true) == 0 && trace.calls == 2 && trace.reads == 1;
        assert Loops.later(trace) == 9 && trace.calls == 3 && trace.reads == 2;
        assert Loops.fieldCount == 5;
        assert new Loops().maximum() == 9;
        assert Loops.automatic(values) == 7;
        assert Loops.factory().equals("acat") && Loops.calls == 1;
        assert Loops.names(names) == 4;
        assert Loops.inferred(Arrays.asList(1,2,3)) == 3;
        assert Loops.bound(values) == 7;
        assert Loops.pending(Arrays.asList(1,2,3)) == 3;
        ArrayList<String> custom = new ArrayList<String>(names) {
            public String get(int i) { return "other"; }
            public Iterator<String> iterator() { throw new AssertionError("unexpected iterator"); }
        };
        assert Loops.indexed(custom) == 10 && Loops.arrayList(custom) == 10;
    }
}
