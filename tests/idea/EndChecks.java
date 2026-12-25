package sample;

import java.util.*;

public final class EndChecks {
    private static void throwsExactly(Class<? extends RuntimeException> type, Runnable action) {
        try {
            action.run();
            throw new AssertionError("Expected " + type);
        } catch (RuntimeException ex) {
            assert ex.getClass() == type : ex;
        }
    }

    public static void main(String[] args) throws Exception {
        Ends sample = new Ends();
        ArrayList<String> strings = new ArrayList<>();
        assert sample.first(strings) == null && sample.last(strings) == null;
        assert sample.guarded(strings) == null && sample.own().isEmpty();
        assert sample.comments(strings) == null && sample.parenthesized(strings) == null;
        assert sample.empty(strings).equals("empty");
        throwsExactly(IllegalStateException.class, () -> sample.atLeastOne(strings));
        sample.insert(strings, "two");
        assert sample.guarded(strings).equals("two");
        sample.insert(strings, "one");
        assert strings.equals(List.of("one", "two"));
        assert sample.first(strings).equals("one") && sample.last(strings).equals("two");
        assert sample.guarded(strings).equals("two") && sample.atLeastOne(strings).equals("one");
        assert sample.comments(strings).equals("one") && sample.parenthesized(strings).equals("two");
        assert sample.oldApi(new LinkedList<>(strings)).equals("one");
        assert sample.iterator(strings).equals("one") && sample.ordered(strings).equals("one");
        assert sample.orderedSet(new LinkedHashSet<>(strings)).equals("one");
        assert sample.deque(new ArrayDeque<>(strings)).equals("one");
        assert sample.literals().equals("a");
        throwsExactly(NoSuchElementException.class, () -> sample.iterator(List.of()));
        throwsExactly(NoSuchElementException.class, () -> sample.ordered(new ArrayList<>()));
        throwsExactly(NoSuchElementException.class, () -> sample.orderedSet(new LinkedHashSet<>()));
        throwsExactly(NoSuchElementException.class, () -> sample.deque(new ArrayDeque<>()));
        throwsExactly(UnsupportedOperationException.class, () -> sample.insert(List.of("a"), "b"));
        Ends.Custom special = new Ends.Custom();
        special.add("original");
        assert sample.custom(special).equals("original");
        assert sample.fake(new Ends.Fake()).equals("fake");
        sample.names.addAll(strings);
        assert sample.own().equals("two") && sample.repeated().equals("two");
        var calls = Ends.class.getDeclaredField("calls");
        calls.setAccessible(true);
        assert (int) calls.get(sample) == 2;
        assert sample.once().equals("one") && (int) calls.get(sample) == 3;
        assert sample.mixed(strings, List.of("one")).equals("one");
        throwsExactly(IndexOutOfBoundsException.class, () -> sample.invalidated(new ArrayList<>(strings)));
        throwsExactly(IndexOutOfBoundsException.class, () -> sample.alias(new ArrayList<>(List.of("x"))));
        assert sample.alias(new ArrayList<>(strings)).equals("two");

        ArrayList<Integer> ints = new ArrayList<>();
        assert !sample.positive(ints) && sample.removeFront(ints) == -1 && sample.removeBack(ints) == -1;
        throwsExactly(IndexOutOfBoundsException.class, () -> sample.rawGet(ints));
        throwsExactly(IndexOutOfBoundsException.class, () -> sample.rawRemove(ints));
        throwsExactly(IndexOutOfBoundsException.class, () -> sample.rawLast(ints));
        assert sample.addAndGet(ints, 7) == 7;
        throwsExactly(IndexOutOfBoundsException.class, () -> sample.reassigned(ints, new ArrayList<>()));
        throwsExactly(IndexOutOfBoundsException.class, () -> sample.changed(ints));
        assert ints.isEmpty();
        ints.addAll(List.of(1, 5, 9));
        assert sample.positive(ints) && sample.byValue(ints, 5);
        assert sample.pairedEnd(ints) == 10 && sample.orderedFirst(new LinkedHashSet<>(ints)) == 1;
        assert sample.removeFront(ints) == 1 && sample.removeBack(ints) == 9 && ints.isEmpty();
    }
}
