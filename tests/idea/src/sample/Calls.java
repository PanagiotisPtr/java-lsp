package sample;

import java.util.*;
import java.util.stream.Stream;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;

class Calls {
    Optional<String> absent() { return null; }
    OptionalInt missingInt() { return null; }
    OptionalLong missingLong() { return null; }
    OptionalDouble missingDouble() { return null; }
    Optional<String> choose(boolean ok) { return ok ? Optional.of("x") : null; }
    Optional<String> value() {
        Optional<String> item = null;
        return item;
    }
    void take(Optional<String> item) {}
    void pass() { take(null); }
    Optional<String> nonNull(@NotNull String s) { return Optional.ofNullable(s); }
    Optional<String> always() { return Optional.ofNullable("x"); }
    Optional<String> empty() { return Optional.ofNullable(null); }
    Optional<String> unsafe(@Nullable String s) { return Optional.of(s); }
    Optional<String> safe(@Nullable String s) { return Optional.ofNullable(s); }
    Optional<String> unknown(String s) { return Optional.ofNullable(s); }
    Optional<String> asserted(String s) {
        Objects.requireNonNull(s);
        return Optional.ofNullable(s);
    }

    boolean equalsSelf(String s) { return s.equals(s); }
    boolean objectsSelf(UUID id) { return Objects.equals(id, id); }
    boolean arraysSelf(int[] data) { return Arrays.equals(data, data); }
    boolean mismatch(String s, Integer n) { return s.equals(n); }
    boolean twoNumbers(int i, long n) { return Objects.equals(i, n); }
    boolean equalLists(List<String> first, List<Long> second) { return first.equals(second); }
    boolean unknownEqual(Object a, Integer b) { return a.equals(b); }
    boolean subtype(Number a, Integer b) { return a.equals(b); }
    boolean content(CharSequence a, String b) { return a.equals(b); }
    boolean different(List<String> a, Set<String> b) { return a.equals(b); }
    boolean method(StringBuilder b) { return b.toString().equals(b.toString()); }
    boolean repeatedCall(Random r) { return Objects.equals(r.nextInt(), r.nextInt()); }

    String concat(int[] data) { return "items=" + data; }
    String concat2(String[][] matrix) { return matrix + " items"; }
    String explicit(long[] data) { return data.toString(); }
    String chars(char[] data) { return String.valueOf(data); }
    String convert(Integer[] data) { return String.valueOf(data); }
    String charsPlus(char[] data) { return "items=" + data; }
    int hash(byte[] data) { return data.hashCode(); }
    int deepHash(String[][] data) { return Objects.hashCode(data); }
    void log(int[] data) { System.out.println(data); }
    void print(char[] data) { System.out.println(data); }
    String append(int[] data) { return new StringBuilder().append(data).toString(); }
    String proper(int[] data) { return Arrays.toString(data); }
    String good(String s) { return s.replace(".", ""); }
    String dot(String s) { return s.replaceAll(".", ""); }
    String split(String s) { return String.join("/", s.split(".")); }

    boolean contains(List<Long> ids) { return ids.contains(1); }
    int index(List<String> names) { return names.indexOf(5); }
    boolean remove(Set<Integer> values) { return values.remove("1"); }
    Integer removeIndex(List<Integer> values) { return values.remove(0); }
    Object key(Map<Long,String> map) { return map.get("1"); }
    boolean has(Map<String,Integer> map) { return map.containsKey(1); }
    boolean hasValue(Map<String,Integer> map) { return map.containsValue("bad"); }
    boolean containsSome(List<Number> numbers) { return numbers.contains(1L); }
    boolean all(List<Long> values, Set<Integer> ids) { return values.containsAll(ids); }
    boolean unknown(List<?> values, String name) { return values.contains(name); }
    <T> boolean generic(List<T> values, T key) { return values.contains(key); }
    boolean wider(List<String> values, Object key) { return values.contains(key); }
    boolean raw(List values, Object key) { return values.contains(key); }
    boolean nested(Map<String, List<Integer>> map, List<Long> data) { return map.containsValue(data); }
    String[] array(List<Integer> ints) { return ints.toArray(new String[0]); }
    String[] narrow(List<Object> objects) { return objects.toArray(new String[0]); }
    String[] match(List<String> names) { return names.toArray(new String[0]); }

    void dropped(String s, List<String> list, int[] data) {
        s.trim();
        s.replace("x", "y");
        list.contains(s);
        list.add(s);
        Math.abs(-2);
        Arrays.copyOf(data, 2);
        Arrays.sort(data);
        Stream.of(s).map(String::trim);
        Objects.requireNonNull(s);
        s.hashCode();
    }
    void assign(String s) {
        s.strip();
        System.out.println(s);
    }
    void consumer(List<String> names) {
        names.forEach(value -> value.trim());
    }
    Optional<String> field = null;
    void change() { field = null; }
    Optional<String> failure() { return Optional.of(null); }
    Optional<String> copy(Optional<String> input) { return input; }
    Optional<String> nullAlias() { String s = null; return Optional.ofNullable(s); }
    Optional<Integer> number(int n) { return Optional.ofNullable(n); }
    Optional<String> branch(String s) {
        if (s != null) return Optional.ofNullable(s);
        return Optional.empty();
    }
    void consume(Optional<String> x) { if (x != null) System.out.println(x); }
    Optional<String> provided() { return Optional.ofNullable(System.getenv("KEY")); }
    void nothing(int[] a, Object[] b) {
        Arrays.asList(a).contains(1);
        Arrays.fill(b, 5);
        Arrays.asList(a);
    }
    String viaObject(int[] a) { return Objects.toString(a); }
    String charsRaw(char[] chars) { return chars.toString(); }
    int hashed(int[] a) { return Arrays.hashCode(a); }
    String join(String s, int[] a) { return s + a; }
    boolean discard(ArrayList<Long> ids) { return ids.contains(Integer.valueOf(1)); }
    boolean clash(String s, Long id) { return Objects.equals(s, id); }
    boolean primitive(int n, Integer value) { return Objects.equals(n, value); }
    boolean stringReference(String s, Object other) { return Objects.equals(s, other); }
    boolean numberEquals(Integer first, Long second) { return first.equals(second); }
    boolean self(Object a, Object b) { return a.equals(b); }
    boolean unrelated(List<Integer> ids, Integer key) { return ids.contains(key); }
    boolean incompatible(List<Long> ids, Number key) { return ids.contains(key); }
    boolean containsNull(List<Long> ids) { return ids.contains(null); }
    boolean wild(List<? extends Number> ids, Integer key) { return ids.contains(key); }
    boolean bound(List<? super String> values, String name) { return values.contains(name); }
    boolean wildcard(List<? extends Number> values) { return values.contains("text"); }
    String[] narrower(List<CharSequence> input) { return input.toArray(new String[0]); }
    Object[] widerArray(List<String> strings) { return strings.toArray(new Object[0]); }
    void discarded(Map<String, Integer> map, String s) {
        map.get(s);
        map.put(s, 42);
        map.remove(s);
        map.size();
        s.length();
        s.indexOf('x');
        s.isBlank();
        s.substring(1);
        s.toString();
        Objects.equals(s, "x");
        Integer.parseInt(s);
        Stream.of(s).count();
        Stream.of(s).forEach(System.out::println);
    }
    String toString(int[] a) { return Arrays.toString(a); }
    String fresh(String s) { return s.replaceFirst(".", ""); }
    String query(String s) { return s.replaceAll("\\.", ""); }
    boolean comparable(String s, Integer i) { return s.equals(i.toString()); }
    String nested(String a) { return a.toLowerCase(Locale.ROOT).replaceAll(".", "/"); }
    boolean same(List<String> options, String key) {
        return options.get(0).equals(options.get(0));
    }
    int wrongSearch(String[] data) { return Arrays.binarySearch(data, 4); }
    int searchRange(Long[] data) { return Arrays.binarySearch(data, 0, data.length, 2); }
    int search(Object[] data) { return Arrays.binarySearch(data, "x"); }
    void wrongFill(String[] names) { Arrays.fill(names, 1); }
    void range(Long[] nums) { Arrays.fill(nums, 0, nums.length, 1); }
    void fill(Integer[] nums) { Arrays.fill(nums, null); }
    void integral(long[] nums) { Arrays.fill(nums, 1); }
    void compatible(Number[] nums) { Arrays.fill(nums, 1); }
    void narrow(String[] names, Object s) { Arrays.fill(names, s); }
    void guarded(String[] names, Object s) { if (s instanceof String) Arrays.fill(names, s); }
    void ignored(String text) {
        try { Integer.parseInt(text); }
        catch (NumberFormatException expected) {}
    }
    boolean checked(List<String> labels, Object key) {
        if (!(key instanceof String)) return false;
        return labels.contains(key);
    }
    boolean unchanged(List<String> labels, Object key) {
        if (!(key instanceof String)) return false;
        key = 123;
        return labels.contains(key);
    }
    boolean discardedGuard(List<String> labels, Object key, boolean ok) {
        if (ok && !(key instanceof String)) return false;
        return labels.contains(key);
    }
    java.util.function.Predicate<Object> lookups(Set<String> names) { return names::contains; }
    java.util.function.Predicate<String> filter(Set<String> names) { return names::contains; }
    java.util.function.IntFunction<String> indexing(List<String> items) { return items::get; }
    void labels(List<String> labels) {
        java.util.function.Predicate<Object> filter = labels::contains;
        java.util.function.Function<String, String> convert = text -> text.strip();
    }
    public Runnable unused(String s) { return () -> s.strip(); }
    int nestedReturn(String s) { return switch(s) { case "a" -> 0; default -> s.length(); }; }
    String staticCall(int[] data) { return java.util.Arrays.toString(data); }
    boolean selfIncrement(int i) { return Objects.equals(i++, i++); }
    boolean sameFields(String[] items, int i) { return items[i].equals(items[i]); }
    static class Dictionary<K, V> extends HashMap<K,V> {
        private final Map<K,V> map = new HashMap<>();
        @Override public V get(Object key) { return map.get(key); }
        @Override public V getOrDefault(Object key, V def) { return map.getOrDefault(key, def); }
        boolean test(Object key) { return map.containsKey(key); }
        boolean any(K key) { return map.containsKey(key); }
    }
    static class Custom {
        boolean contains(Object o) { return true; }
        boolean equals(int i) { return false; }
        String ofNullable(Object value) { return ""; }
        String test() { return ofNullable(null); }
    }
}
