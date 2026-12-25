package sample;

import java.util.*;

class Ends {
    final List<String> names = new ArrayList<>();
    private int calls;
    private List<String> next() { calls++; return names; }

    String first(List<String> list) {
        return list.isEmpty() ? null : list.get(0);
    }
    String last(List<String> list) {
        if (list.isEmpty()) return null;
        return list.get(list.size() - 1);
    }
    int removeFront(List<Integer> list) {
        if (!list.isEmpty()) return list.remove(0);
        return -1;
    }
    int removeBack(List<Integer> list) {
        if (list.size() > 0) {
            return list.remove(list.size() - 1);
        }
        return -1;
    }
    void insert(List<String> list, String s) {
        list.add(0, s);
    }
    String own() {
        return !this.names.isEmpty() ? this.names.get(this.names.size() - 1) : "";
    }
    boolean positive(List<Integer> list) {
        return !list.isEmpty() && list.get(0) > 0;
    }
    String atLeastOne(List<String> list) {
        if (list.size() < 1) throw new IllegalStateException();
        return list.get(0);
    }
    String guarded(ArrayList<String> list) {
        if (list.size() == 1) return list.get(0);
        return list.size() >= 2 ? list.get(list.size()-1) : null;
    }
    String iterator(List<String> list) {
        return list.iterator().next();
    }
    String ordered(SequencedCollection<String> items) {
        return items.iterator().next();
    }
    String orderedSet(LinkedHashSet<String> items) {
        return items.iterator().next();
    }
    String unordered(Set<String> items) {
        return items.iterator().next();
    }
    String deque(Deque<String> list) { return list.iterator().next(); }
    int rawGet(List<Integer> list) { return list.get(0); }
    int rawRemove(List<Integer> list) { return list.remove(list.size() - 1); }
    int rawLast(List<Integer> list) { return list.get(list.size() - 1); }
    String empty(List<String> list) {
        try {
            return list.get(0);
        } catch (IndexOutOfBoundsException expected) {
            return "empty";
        }
    }
    String invalidated(List<String> list) {
        if (list.isEmpty()) return null;
        list.clear();
        return list.get(0);
    }
    String alias(List<String> list) {
        List<String> other = list;
        if (!list.isEmpty()) {
            other.remove(0);
            return list.get(0);
        }
        return null;
    }
    String mixed(List<String> a, List<String> b) {
        return a.get(b.size() - 1);
    }
    boolean byValue(List<Integer> list, Integer n) { return list.remove(n); }
    int boxedIndex(Map<Integer, Integer> map) { return map.get(0); }
    String repeated() { return next().get(next().size()-1); }
    String once() { return next().get(0); }
    String literals() { return List.of("a", "b").get(0); }
    String oldApi(LinkedList<String> list) {
        return list.isEmpty() ? null : list.get(0);
    }
    String comments(List<String> list) {
        return list.isEmpty() ? null : list.get(/* first */ 0);
    }
    String parenthesized(List<String> list) {
        return list.isEmpty() ? null : (list).get((list.size() - 1));
    }
    void append(List<String> list, String s) {
        list.add(list.size(), s);
        list.add(s);
    }
    @SuppressWarnings("SequencedCollectionMethodCanBeUsed")
    String suppressed(List<String> list) { return list.get(0); }

    static class Fake {
        String get(int index) { return "fake"; }
        String getFirst() { return "different"; }
    }
    String fake(Fake list) { return list.get(0); }

    static class Custom extends ArrayList<String> {
        @Override public String getFirst() { return "different"; }
    }
    String custom(Custom list) { return list.isEmpty() ? null : list.get(0); }

    int pair(List<Integer> a) { return a.get(0) + a.get(1); }
    boolean paired(List<Integer> a) { return Objects.equals(a.get(0), a.get(1)); }
    boolean nestedPair(List<String> a) { return Objects.equals(a.get(0).trim(), a.get(1).trim()); }
    boolean same(List<Integer> a) { return a.get(0).equals(a.get(0)); }
    int unrelated(List<Integer> a, List<Integer> b) { return a.get(0) + b.get(1); }
    int pairedEnd(List<Integer> a) { return a.get(0) + a.get(a.size()-1); }
    int varying(List<Integer> a, int n) { return a.get(0) + a.get(n); }
    int different(List<Integer> a) { return a.get(2) - a.get(0); }
    int separate(List<Integer> a) {
        int first = a.get(0);
        return first + a.get(1);
    }
    int either(List<Integer> a, boolean b) { return b ? a.get(0) : a.get(1); }
    int within(List<Integer> a) {
        if (a.size() >= 2 && a.get(0) < a.get(1)) return a.get(0);
        return 0;
    }
    int addAndGet(List<Integer> a, int n) {
        a.add(n);
        return a.get(a.size()-1);
    }
    static boolean mutate(List<Integer> a) { a.clear(); return true; }
    int changed(List<Integer> a) {
        if (!a.isEmpty() && mutate(a)) return a.get(0);
        return -1;
    }
    int reassigned(List<Integer> a, List<Integer> b) {
        if (!a.isEmpty()) {
            a = b;
            return a.get(0);
        }
        return -1;
    }
    int factory(Integer[] a) { return List.of(a).get(0); }
    int orderedFirst(LinkedHashSet<Integer> set) { return set.iterator().next(); }
    int asList(List<Integer> list) { return list.get(0x0); }
    int expression(List<Integer> list) { return list.get(1 - 1); }
    int variable(List<Integer> list) { final int start = 0; return list.get(start); }
}
