package sample;

import java.util.List;
import java.util.stream.Stream;

final class Completion {
    String string(String s) { return s.sub/*?sub*/; }
    String generic(List<String> items) { return items.get(0).toUp/*?toUp*/; }
    String lower(String s) { return s.toLo/*?toLo*/; }
    String localScope(String s) { return s.tri/*?tri*/; }
    Object collections() { return java.util.Collections.emp/*?emp*/; }
    Object optional() { return java.util.Optional.ofN/*?ofN*/; }
    Object comparable() { return Integer.com/*?com*/; }
    Object inherited() { return new java.util.ArrayList<String>().ind/*?ind*/; }
    java.util.function.ToIntFunction<String> methodRef() { return String::len/*?len*/; }
    Object pipe(Stream<String> stream) { return stream.ma/*?ma*/; }
    String local(Labels labels) { return labels.get/*?get*/; }
    Object flags() { return Integer.par/*?par*/; }
    Object self() { return this.gre/*?gre*/; }

    String green() { return ""; }
    int green(int n) { return n; }
    String grey() { return ""; }

    String renameTarget(int n) { return ""; }
    int reserved(int n) { return 1; }
    int overloaded(String s) { return s.length(); }

    static class Labels {
        String getTitle() { return ""; }
        String getDescription(int n) { return ""; }
        private int getId() { return 0; }
    }
}

class Scenarios<T extends CharSequence> {
    interface Metric {
        default int measure() {return 1;}
        default int measurement() {return 2;}
        static long measureAll() {return 0;}
    }
    static class Parent {
        protected String provideLabel() {return "";}
        String provideName() {return "";}
        private String provideKey() {return "";}
    }
    static class Child extends Parent implements Metric {
        int mine;
        static int mimics;
        String inherit(){return super.prov/*?inherited*/;}
        String privateMember(){return this.prov/*?private*/;}
        long defaults(){return this.measu/*?default*/;}
        int staticView(){return Child.mi/*?static*/;}
        int selected(){return this.mi/*?instance*/;}
    }
    enum Status { READY, READING, RESTING, DONE }
    sealed interface Expr permits Word, Scalar {}
    record Word(String spelling, int speed) implements Expr {}
    record Scalar(long size) implements Expr {}
    record Pair<A,B>(A first, B second) {}
    Object recordLabel(Word w){return w.sp/*?record*/;}
    Object recordGeneric(Pair<List<String>,Long> pair){return pair.first().get(0).str/*?recordType*/;}
    Object enumNames(){return Status.RE/*?enumConstants*/;}
    Object enumStatic(){return Status.val/*?enumMethods*/;}
    Object enumObject(Status status){return status.or/*?enumMember*/;}
    Object bound(T text){return text.ch/*?bound*/;}
    Object param(java.util.List<? extends Number> xs){return xs.get(0).int/*?wildcard*/;}
    Object matrix(String[][] table){return table[0].le/*?arrayLength*/;}
    Object arrays(int[] ns){return ns.cl/*?arrayClone*/;}
    Object arrayBase(long[] longs){return longs.to/*?arrayObject*/;}
    Object arrayAccess(String[] words){return words[0].toL/*?arrayElement*/;}
    Object cast(Object v) {return ((java.util.List<String>)v).str/*?cast*/;}
    Object conditional(boolean b,String old,String text){return (b?old:text).rep/*?conditional*/;}
    Object basic(String text){return text.lastI/*?overload*/;}
    Object stream(List<String> strings){return strings.stream().fi/*?stream*/;}
    Object map(Stream<String> strings){return strings.map(s -> s.toU/*?lambda*/);}
    Object mapBody(Stream<String> strings){return strings.map(s -> {return s.st/*?block*/;});}
    Object lengths(List<List<String>> xs){return xs.stream().flatMap(List::stream).map(text -> text.le/*?flatMap*/);}
    Object identity(List<String> xs){return xs.stream().map(String::trim).findFirst().or/*?optional*/;}
    Object nested(List<String> xs){return xs.iterator().ne/*?iterator*/;}
    Object collect(Stream<Integer> numbers){return numbers.reduce(0,Integer::su/*?reduce*/);}
    java.util.function.Function<String,Integer> parse(){return Integer::par/*?parse*/;}
    java.util.function.Predicate<String> blank(){return String::is/*?predicate*/;}
    java.util.function.Supplier<String> get(String s){return s::to/*?boundRef*/;}
    java.util.function.BiFunction<String,Integer,String> slice(){return String::su/*?unbound*/;}
    Object mapping(java.util.Map<String, String> labels){return labels.entrySet().iterator().next().ge/*?entry*/;}
    Object mapValue(java.util.Map<String, String> labels){return labels.computeIfAbsent("one", k -> k.su/*?mapKey*/);}
    Object optional(java.util.Optional<String> opt){return opt.orElse("").sta/*?optionalType*/;}
    Object factory(){return List.of("one").get(0).co/*?factory*/;}
    Object local() {var name = "sales";return name.toUpp/*?var*/;}
    Object pattern(Object input) {if(input instanceof Word word){return word.sp/*?pattern*/;}return null;}
    Object negative(Object input) {if(!(input instanceof String s))return null;return s.sta/*?earlyReturn*/;}
    Object match(Expr x){return switch (x){case Word w->w.sp/*?switchCase*/;case Scalar s->0;};}
    Object recordPattern(Expr x){if(x instanceof Word(String s,int n))return s.rep/*?recordPattern*/;return null;}
    Object mailbox() {return java.util.concurrent.CompletableFuture.completedFuture("one").then/*?future*/;}
    Object math(){return Math.ab/*?math*/;}
    Object sort(){return java.util.Comparator.com/*?comparator*/;}
    Object entry(){return java.util.Map.Entry.com/*?innerStatic*/;}
    Object direct(){return "text".co/*?literal*/;}
    Object literal(){return (1 + "text").toUp/*?concat*/;}
    Object literalClass(){return String.class.getDec/*?classLiteral*/;}
    Object builder(){return new StringBuilder().append("x").ins/*?builder*/;}
    Object iterable(java.util.Set<String> set){return set.re/*?set*/;}
    Object wild(List<?> xs){return xs.get(0).ha/*?unbounded*/;}
    Object clazz(Class<? extends Number> c) throws Exception {return c.getDeclaredConstructor().newInstance().fl/*?reflect*/;}
    Object chars(CharSequence text){return text.sub/*?chars*/;}
    Object jdk(String text){return text.split/*?java21*/;}
    Object peer(Completion.Labels labels){return labels.get/*?access*/;}
    Object types(){return java.time.LocalDate.no/*?localDate*/;}
    Object annotation(){return Deprecated.class.getA/*?annotation*/;}
    Object numbers(){return java.math.BigInteger.ONE.bi/*?constant*/;}
    Object primitiveCast(){return ((Integer)1).by/*?boxed*/;}
    Object thunk(){return java.util.function.Function.<String>identity().an/*?explicit*/;}
}


class MoreCompletions {
    Object arrayMap(String[] s){return s.ma/*?arrayMap*/;}
    Object arrayFor(int[] ns){return ns.forE/*?arrayFor*/;}
    Object arrayList(int[] ns){return ns.to/*?intsTo*/;}
    Object arrObject(String[] a){return a.to/*?wordsTo*/;}
    Object arrayBool(boolean[] v){return v.to/*?boolTo*/;}
    Object arraySort(Object[] a){return a.so/*?arraySort*/;}
    Object arraySource(String[] a){return a.str/*?arrayStream*/;}
    Object arrayIndex(String[] a){return a.fi/*?arrayFind*/;}
    Object mapList(List<Integer> items){return items.ma/*?listMap*/;}
    Object collectList(List<String> labels){return labels.co/*?listCollect*/;}
    Object matchSet(java.util.Set<String> labels){return labels.an/*?setAny*/;}
    Object listFilter(java.util.Collection<String> a){return a.fil/*?collectionFilter*/;}
    Object labels(List<String> l){return l.to/*?listTo*/;}
    Object nested(java.util.Optional<String> value){return value.to/*?optionalTo*/;}
    Object mapKeys(java.util.Map<String, String> labels){return labels.ma/*?mapMap*/;}
    Object arrayCount(double[] ns){return ns.co/*?doubleCount*/;}
    Object boxedObject(Integer n){return n.com/*?integerCompare*/;}
    Object longArray(long[] ns){return ns.su/*?arraySum*/;}
    Object wildcardBound(List<? super String> xs){return xs.get(0).to/*?lowerBound*/;}
    Object typeBound(List<? extends Number> xs){return xs.get(0).intV/*?intValue*/;}
    <T extends Comparable<T> & CharSequence> Object compounded(T t){return t.co/*?intersect*/;}
    Object referenceList(List<String> words){return words::co/*?collectionRef*/;}
}


class Scope<TargetType extends Number> {
    static int uniqueStatic;
    static String uniqueString(){return "";}
    private final String uniqueText = "";
    String uniqueMember(){return "";}
    String unnecessary(){return "";}
    Object uniqueLocal(String uniqueParam) {
        String uniqueVariable = "a";
        if (uniqueParam.isEmpty()) { String uniqueHidden = ""; }
        return unique/*?locals*/;
    }
    static Object method() { return unique/*?statics*/; }
    Object names(TargetType payloadOne) {
        int payloadOther = 0;
        return payload/*?parameters*/;
    }
    Object outer() {
        class Sub {
            String uniqueExtra;
            Object child() { return unique/*?outer*/; }
        }
        return null;
    }
    static class Nested { Object child() {return unique/*?outerStatic*/;} }
    TargetTy/*?typeParameter*/ field;
    private static class NodeOfScope { NodeOfScope(int n) {} }
    Object node() {return new NodeOfS/*?localCtor*/;}
    String string() {return new StringBui/*?builderCtor*/;}
    List<Integer> assigned() {return new ArrayLi/*?arrayListCtor*/;}
    Object entry() {return java.util.Map.En/*?nestedType*/;}
    void decl(java.util.Map.En/*?nestedDecl*/ e) {}
    void number(java.math.BigDec/*?bigType*/ n) {}
    void imported(ArrayLi/*?arrayList*/ a) {}
    void path(java.util.concur/*?package*/.TimeUnit unit) {}
    void type(Class<? extends java.io.InputStr/*?inputBound*/> c) {}
    void functional(java.util.function.ToIntFu/*?interfaceType*/<String> f) {}
    java.util.List<String> values(){ return java.util.Arrays.asL/*?asList*/; }
    Object cls(){return Scope.cl/*?scopeClass*/;}
    Object str(){return String.cl/*?stringClass*/;}
    void object(Object x){ if(x instanceof Strin/*?patternType*/) {} }
    void annotation() {class Inner { @Overri/*?override*/ public String toString(){return "";} }}
    @Deprecat/*?deprecation*/ void old() {}
    @SuppressWar/*?warnings*/ void silence(){}
    void branches(Object v) {
        if(v instanceof String verifiedName){System.out.println(verified/*?patternLocal*/);}
        System.out.println(verified/*?patternOutside*/);
    }
    Object localLambda(List<String> strings) {
        return strings.stream().map(renamedValue->renamedV/*?lambdaLocal*/);
    }
    Object loop(List<String> strings) {
        for(String insideName:strings) {System.out.println(insideN/*?loopLocal*/);}
        return insideN/*?loopOutside*/;
    }
    Object nestedMethod(String optionLeft, String optionRight) {
        String optionFinal = option/*?initializer*/;
        return option/*?declared*/;
    }
    Object reference() {return java.util.stream.Collectors.join/*?staticMethod*/;}
    void recordType(Scenarios.Wo/*?sourceNestedType*/ w){}
    Object enumType(){return Scenarios.St/*?sourceNestedExpr*/;}
    Object localReference(java.util.Map.Entry<String,String> pair){return pair.get/*?nestedValue*/;}
    void strings(String s) { if(s==null) thr/*?throw*/; }
    int ret() { retu/*?return*/; }
    boolean is(Object o) {return o insta/*?instanceof*/;}
    Object nul() {return nul/*?null*/;}
    boolean yes() {return tru/*?true*/;}
    boolean no() {return fal/*?false*/;}
}

