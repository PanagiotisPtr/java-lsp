"""Check Kotlin extensions, receivers and standard-library inference with kotlinc."""
import argparse
import os
from pathlib import Path
import re
import subprocess as sp
from zipfile import ZipFile

from fixtures import KOTLIN, ROOT, get_cp
from lsp import Lsp, at
from mixed import compile_source

API = """package demo
fun String.welcome(prefix: String = ""): String = prefix + this
fun Int.welcome(prefix: String = ""): String = prefix + this
fun String.clean(): String = trim().welcome()
fun String.describe(): String = welcome(this.substring(1))
fun IntArray.item(): Int = get(0)
typealias Strings<T> = HashMap<String,T>
fun take(m:Map<Int,String>,s:String): String = s
fun grouped(vararg ints:Int, block:(Int)->String):String = block(ints.size)
fun <R> R.checked():Int where R:CharSequence, R:Comparable<R> = 1
fun flags(first:Boolean, second:Boolean):Boolean = first && second
fun useStrings(values:Strings<Int>): Int = values.size
val IntArray.tailIndex:Int get() = size - 1
val String.tailIndex: Int get() = length - 1
val String?.emptyOk: Boolean get() = this == null || this.isEmpty()
val <T> List<T>.headValue:T get() = get(0)
val <T> Array<out T>.headValue:T get() = get(0)
fun <T,R> T.doScope(block:T.()->R):R = block()
fun <R> String.doIndex(n:Int, block:String.(Int)->R):R = block(n)
fun checkLength(s:String, block:String.(Int)->Boolean):Boolean = s.block(1)
fun <R> testScope(s:String, block:String.()->R):R = s.block()
fun <R> receiverList(s:List<String>, block:List<String>.()->R):R = s.block()
fun <T> Array<T>.itemZero(): T = get(0)
@JvmName("sortedChoice")
fun <T: Comparable<T>> Array<out T>.rankChoice(): String = "bounded"
@JvmName("normalChoice")
fun <T> Array<out T>.rankChoice(): Boolean = false
class NonComparable
fun <T> List<T>.rankList(): Int = 0
@JvmName("rankDouble")
fun List<Double>.rankList(): String = "double"
fun outputLength(f: (String) -> CharSequence): Int = f("hi").length
fun failNow(v: String): Nothing = error(v)
fun upper(v: Any): String = v.toString().uppercase()
fun truth(v: String): Boolean = v.isNotEmpty()
fun failIfNegative(input:Int): Boolean = if(input < 0) failNow("negative") else true
fun maybeList():List<String?> = listOf(null)
fun maybeArray():Array<String?> = arrayOfNulls(1)
fun <T> itemsOf(v:T):List<T?> = listOf(v,null)
fun maybeMap():Map<String,List<Int?>> = mapOf("a" to listOf(1,null))
fun ints(a: IntArray): Iterable<Int> = a.asIterable()
fun <T> usingIterator(block:()->Iterator<T>):List<T> = block().asSequence().toList()
fun <R> R.asListFrom(block:R.()->Iterator<String>): List<String> = block().asSequence().toList()
infix fun String.twiceWith(other: String): String = this + other + this
fun <T:Any> onlyNonNull(arg:T):T = arg
class Box<T>(val data: List<T>) {
 operator fun get(i:Int):T = data[i]
 operator fun set(i: Int, v:T) {}
 operator fun contains(v:T): Boolean = data.contains(v)
 operator fun plus(v:T): Box<T> = this
 operator fun get(i:Int,j:Int): String = data[i].toString()
}
class Word {
 operator fun plus(o: Int):String = o.toString()
 operator fun get(key:String): String = key
}
class Plain {
 fun get(key: Int): Int = key
 fun plus(value: Int): Boolean = value == 0
}
fun read(b:Box<String>) = b[1].uppercase() + b[0]
fun add(b:Box<String>) = b + "hi"
fun read(m:Map<String,Int>) = m["foo"]?.plus(1)
fun edit(b:Box<String>) { b[1] = "yes"; val ready = "hi" in b }
fun tiles(m: Array<Array<String>>, i:Int) = m[i][0]
fun <T, C:MutableCollection<in T>> save(items: Iterable<T>, into: C): C {
    into.addAll(items)
    return into
}
fun <T> MutableCollection<in T>.saveItems(items: Iterable<T>):Boolean = addAll(items)
fun <T, C:MutableCollection<in T>> store(items: Iterable<T>, into: C):Boolean = into.saveItems(items)
fun <T> List<T>.fromFirst():T = first()
fun <C:List<String>> fromBound(values:C):String = values.fromFirst()
data class JvmRow(val title:String, val id:Int)
fun emptyStrings():List<String> = emptyList()
fun IntArray.extended(to:Int = size) = to
fun <T:Any> freshList(values: List<T>): MutableList<T> = values.toCollection(ArrayList())
typealias Labels<E> = LinkedHashSet<E>
fun Map<String,Int>.kind():String = "plain"
@JvmName("mutableKind")
fun MutableMap<String,Int>.kind():Boolean = true
fun vowels():Map<String,Int> = emptyMap()
fun mutableVowels():MutableMap<String,Int> = mutableMapOf()
fun defaultNames():List<String> = if (true) emptyList() else listOf("")
fun varied(flag:Boolean) = if (flag) 42L else 0
fun selectName(flag:Boolean) = when {flag -> "yes"; else -> null}
fun guarded(get: () -> Long) = try {get()} catch(e:Exception) { 0L }
annotation class Marker
class NormalClass
fun markerType(type: kotlin.reflect.KClass<out Annotation>) = "ok"
fun <T: Annotation> asMarker(type: Class<T>): String = "value"
fun defaultReader(read: (Int) -> String = { x -> x.toString() }) = read(2)
class Emitter {
    fun emit(n: Int): String = n.toString()
}
fun fromCallback(f:(Int)->String):String=f(23)
fun fromClass(c:kotlin.reflect.KClass<*>) = 1
fun `when`(item: Int): Long = item.toLong()
fun <T> passArray(values:Array<T>):Array<T> = values
class Delegate<T>(val values:Array<T?>) {
    constructor(n:Int) : this(newArray(n))
}
@Suppress("UNCHECKED_CAST")
fun <V> newArray(n:Int): Array<V?> = arrayOfNulls<Any>(n) as Array<V?>
fun <R:Comparable<R>> compare(a:R,b:R):Int = compareValues(a,b)
"""
CASES = [
    ('data.first()', 'first'), ('data.firstOrNull()', 'firstOrNull'),
    ('data.map { it.length }', 'map'), ('arr.first()', 'first'),
    ('listOf("a", "b")', 'listOf'), ('"hi".let { it.length }', 'let'),
    ('data.joinToString(",")', 'joinToString'), ('s.isNullOrEmpty()', 'isNullOrEmpty'),
    ('data.map { s -> s.trim() }.first()', 'first'), ('data.filter { x -> x.isNotEmpty() }','filter'),
    ('data.map(String::length)', 'map'), ('data.get(0)', 'get'),
    ('data[0].lowercase()', 'lowercase'), ('"ok".uppercase()', 'uppercase'),
    ('"a".welcome()', 'welcome'), ('1.welcome("id:")', 'welcome'),
    ('"hi".clean()', 'clean'), ('"hello".describe()', 'describe'),
    ('arr.item()', 'item'), ('data.map { it.length }.first()', 'first'),
    ('data.map { it.clean() }', 'map'),
    ('s.let { it?.trim() }', 'let'), ('s.let { it?.length ?: 0 }', 'let'),
    ('arr.filterTo(ArrayList<Int>()) { it > 0 }', 'filterTo'),
    ('data.toCollection(HashSet<String>())', 'toCollection'),
    ('take(HashMap<Int, String>(),"ok")', 'take'), ('useStrings(Strings<Int>())', 'useStrings'),
    ('data.maxOf { it.length }','maxOf'), ('arr.maxOf { it }', 'maxOf'),
    ('maxOf(1,2)', 'maxOf'), ('maxOf(1u,2u)', 'maxOf'),
    ('require(3 in 1..5) { "no" }', 'require'),
    ('java.io.FileInputStream("a").use { it.read() }', 'use'),
    ('grouped(1,2,3) { "str" }', 'grouped'),
    ('grouped(*arr) { "bar" }', 'grouped'),
    ('grouped(ints=arr) { "test" }', 'grouped'),
    ('grouped { it.toString() }', 'grouped'),
    ('"hi".checked()', 'checked'),
    ('flags(n < 5, n > (4))', 'flags'),
    ('take(HashMap<Int, String>(4),"ok")', 'take'),
    ('n.toString()', 'toString'), ('n.toString(16)', 'toString'),
    ('Int.MAX_VALUE','MAX_VALUE'),
    ("ByteArray(n)", "ByteArray"),
    ("IntArray(n) {it+1}", "IntArray"),
    ("Array(n){it.toString()}", "Array"),
    ("List(n){it.toString()}", "List"),
    ("arrayOf(1,2,3)", "arrayOf"),
    ("byteArrayOf(1,2,3)", "byteArrayOf"),
    ("Array(n){it.toString()}.first()", "first"),
    ("ByteArray(2).size", "size"),
    ("intArrayOf(1).map{it+1}", "map"),
    ("arr[0].toLong()", "toLong"),
    ("String(byteArrayOf(2))", "String"),
    ("byteArrayOf(-128,0x7f)", "byteArrayOf"),
    ("intArrayOf(n)", "intArrayOf"),
    ("shortArrayOf(1,2)", "shortArrayOf"),
    ("arrayOfNulls<String>(n)", "arrayOfNulls"),
    ("listOf(1,2).map { it+1 }", "map"),
    ("arr[0].toLong().toByte()", "toByte"),
    ("arr.map { it + 1 }", "map"),
    ("arr.map { it.toString() }", "map"),
    ("arr.first()", "first"),
    ("intArrayOf(n).first()", "first"),
    ("arrayOf(2).map { it + 1 }", "map"),
    ("ByteArray(2).map { it }", "map"),
    ("arr.forEach { println(it) }", "forEach"),
    ("arr.filter { it > 2 }", "filter"),
    ("arr.asList()", "asList"),
    ("arr.joinToString()", "joinToString"),
    ("arr.iterator()", "iterator"),
    ("booleanArrayOf(true,false)", "booleanArrayOf"),
    ("emptyArray<String>()", "emptyArray"),
    ("ByteArray(2).get(0)", "get"),
    ("arrayOf(1,2).get(1)", "get"),
    ("1.toLong()", "toLong"),
    ("3.plus(2)", "plus"),
    ("1.compareTo(2)", "compareTo"),
    ("longArrayOf(3)", "longArrayOf"),
    ("arr.indices", "indices"),
    ("arrayOf('a').lastIndex", "lastIndex"),
    ("arr.lastIndex", "lastIndex"),
    ("IntArray(n) {it*2}.lastIndex", "lastIndex"),
    ("IntArray(n).isEmpty()", "isEmpty"),
    ("byteArrayOf(-2,3).asList()", "asList"),
    ("intArrayOf().size", "size"),
    ("doubleArrayOf(1.0,2.0)", "doubleArrayOf"),
    ("charArrayOf('!')", "charArrayOf"),
    ("arrayOf(\"a\").get(0)", "get"),
    ("arrayOfNulls<String>(1).get(0)", "get"),
    ("arrayOf(1).first()", "first"),
    ("1.toByte().toInt()", "toInt"),
    ("arr.tailIndex", "tailIndex"),
    ("\"ok\".tailIndex", "tailIndex"),
    ("s.emptyOk", "emptyOk"),
    ("data.headValue", "headValue"),
    ("arrayOf(2).headValue", "headValue"),
    ("arrayOf('a').headValue", "headValue"),
    ("intArrayOf(n).tailIndex", "tailIndex"),
    ("1.rangeTo(3).first", "first"),
    ("\"ab\".lastIndex", "lastIndex"),
    ("\"xy\".indices", "indices"),
    ("arrayOfNulls<String>(1).get(0)?.length", "length"),
    ("\"ok\".doScope { length }", "doScope"),
    ("\"ok\".doScope { this.trim() }", "doScope"),
    ("\"ok\".doIndex(1) { this.substring(it) }", "doIndex"),
    ("\"ok\".doIndex(2) { i -> length + i }", "doIndex"),
    ("testScope(\"ok\") { length }", "testScope"),
    ("checkLength(\"ok\") { i -> length > i }", "checkLength"),
    ("\"ok\".run { length }", "run"),
    ("\"hi\".run { trim() }", "run"),
    ("with(\"ab\") { length }", "with"),
    ("\"x\".apply { uppercase() }", "apply"),
    ("\"a\".run { this.length }", "run"),
    ("with(listOf(\"a\")) { first().length }", "with"),
    ("with(data) { joinToString(\",\") }", "with"),
    ("with(data) { get(0) }", "with"),
    ("receiverList(data) { size }", "receiverList"),
    ("\"ok\".let { it.length }", "let"),
    ("run { 3 }", "run"),
    ("runCatching { \"a\" }", "runCatching"),
    ("\"hi\".runCatching { length }", "runCatching"),
    ("arrayOfNulls<String>(1).fill(null)", "fill"),
    ("arrayOfNulls<String>(n).get(0)", "get"),
    ("arrayOfNulls<String>(1).itemZero()", "itemZero"),
    ("arrayOf<String?>(null).get(0)", "get"),
    ("listOf<String?>(null).first()", "first"),
    ("listOf<String?>(null).get(0)", "get"),
    ("listOf<String?>(s).first()?.length", "length"),
    ("arrayOf(2).rankChoice()", "rankChoice"),
    ("arrayOf(\"test\").rankChoice()", "rankChoice"),
    ("arrayOf(NonComparable()).rankChoice()", "rankChoice"),
    ("listOf(1.0).rankList()", "rankList"),
    ("listOf(2).rankList()", "rankList"),
    ("outputLength(::upper)", "outputLength"),
    ("outputLength(::failNow)", "outputLength"),
    ("outputLength { it.uppercase() }", "outputLength"),
    ("arrayOf(2.0).maxOrNull()", "maxOrNull"),
    ("arrayOf(1).sort()", "sort"),
    ("arrayOf(2.0f).maxOrNull()", "maxOrNull"),
    ("listOf(1.0).maxOrNull()", "maxOrNull"),
    ("arrayOf(2.0).minOrNull()", "minOrNull"),
    ("arr.withIndex()", "withIndex"),
    ("arr.asSequence()", "asSequence"),
    ("arr.sortedBy { it }", "sortedBy"),
    ("arrayOf(\"test\").sort()", "sort"),
    ("\"etc\".toList()", "toList"),
    ("arr.maxOrNull()", "maxOrNull"),
    ("data.map(String::trim)", "map"),
    ("data.map(String::uppercase)", "map"),
    ("data.map(::upper)", "map"),
    ("arr.map(\"abc\"::substring)", "map"),
    ("data.map(::truth)", "map"),
    ("data.map(String::hashCode)", "map"),
    ("data.map(String::isEmpty)", "map"),
    ("maybeList().get(0)", "get"),
    ("maybeList().first()", "first"),
    ("maybeArray().get(0)", "get"),
    ("maybeArray().itemZero()", "itemZero"),
    ("itemsOf(\"example\").first()", "first"),
    ("maybeList().first()?.length", "length"),
    ("maybeMap().getValue(\"a\").first()", "first"),
    ("usingIterator { arr.iterator() }", "usingIterator"),
    ("usingIterator { \"abc\".iterator() }", "usingIterator"),
    ("data.asListFrom { iterator() }", "asListFrom"),
    ("usingIterator { data.iterator() }", "usingIterator"),
    ("\"a\" to n", "to"),
    ("1 shl 2", "shl"),
    ("1L shl 2", "shl"),
    ("1L ushr n", "ushr"),
    ("n or 3", "or"),
    ("mapOf(\"a\" to 3)", "mapOf"),
    ("1..n", ".."),
    ("0..<n", "..<"),
    ("n downTo 1 step 2", "step"),
    ("0 until n", "until"),
    ("\"hi\" twiceWith \"you\"", "twiceWith"),
    ("(n downTo 1).first", "first"),
    ("listOf(\"a\" to n).first()", "first"),
    ("listOf(null, \"ok\").first()", "first"),
    ("listOf(\"ok\", s).first()", "first"),
    ("listOf(n, null).first()", "first"),
    ("listOf(null, n).get(0)", "get"),
    ("(\"a\" to null).first", "first"),
    ("onlyNonNull(\"test\")", "onlyNonNull"),
    ("s.toString()", "toString"),
    ("s.hashCode()", "hashCode"),
    ("s.equals(\"a\")", "equals"),
    ("s?.length", "length"),
    ("n.toString()", "toString"),
    ("s?.hashCode()", "hashCode"),
    ("s.isNullOrBlank()", "isNullOrBlank"),
    ("s.isNullOrEmpty()", "isNullOrEmpty"),
    ("s?.trim()?.uppercase()", "uppercase"),
    ("\"xyz\"[n].uppercaseChar()", "uppercaseChar"),
    ("\"ok\".get(0)", "get"),
    ("\"abc\"[1]", "["),
    ("arr[1]", "["),
    ("data[0]", "["),
    ("Word()[\"foo\"]", "["),
    ("Word() + n", "+"),
    ("Box(data)[0]", "["),
    ("Box(data)[1, 2]", "["),
    ("Box(data) + \"ok\"", "+"),
    ("\"hi\" in Box(data)", "in"),
    ("\"hi\" !in Box(data)", "!in"),
    ("mapOf(1 to \"ok\")[1]", "["),
    ("mapOf(\"x\" to n)[\"k\"]", "["),
    ("mapOf(1 to \"ok\").get(1)", "get"),
    ("arr[0]+1", "+"),
    ("data[1][0]", "["),
    ("arrayOf(\"test\")[n]", "["),
    ("mapOf(1 to \"x\")[1]?.length", "length"),
    ("\"a\"+\"b\"", "+"),
    ("n-1", "-"),
    ("n+1", "+"),
    ("arr.size - 1", "-"),
    ("arr[arr.size - 1]", "["),
    ("1L / n", "/"),
    ("n * 2", "*"),
    ("n - 2L", "-"),
    ("arr.lastIndex - n", "-"),
    ("0 - (n * 3 + 5) / 10 + 1", "/"),
    ("\"123\" + n", "+"),
    ("2 in 1..n", "in"),
    ("data + \"foo\"", "+"),
    ("save(data,ArrayList<String>())", "save"),
    ("store(data,ArrayList<String>())", "store"),
    ("fromBound(data)", "fromBound"),
    ("ArrayList<String>().saveItems(data)", "saveItems"),
    ("ArrayList<Any>().saveItems(data)", "saveItems"),
    ("HashMap<String,Int>().entries", "entries"),
    ("HashMap<String,Int>().keys", "keys"),
    ("HashMap<String,Int>().values", "values"),
    ("HashMap<String,Int>().entries.iterator().next().value", "value"),
    ("listOf(Pair(n, \"word\")).map { (index, word) -> word.length + index }", "map"),
    ("JvmRow(\"a\", n).let { (text, number) -> text.length + number }", "let"),
    ("JvmRow(\"a\", n).let { (_, number) -> number }", "let"),
    ("String::class.java", "java"),
    ("Long::class.java", "java"),
    ("Long::class.javaPrimitiveType", "javaPrimitiveType"),
    ("Long::class.javaObjectType", "javaObjectType"),
    ("emptyStrings()", "emptyStrings"),
    ("data.maxOf { it.length.toDouble() }", "maxOf"),
    ("arr.extended()", "extended"),
    ("data.minOf { it.length.toFloat() }", "minOf"),
    ("data.maxOf { it.length }", "maxOf"),
    ("data.maxBy { it.length }", "maxBy"),
    ("data.toCollection(LinkedHashSet())", "toCollection"),
    ("data.toCollection(Labels())", "toCollection"),
    ("data.toCollection(ArrayList(n))", "toCollection"),
    ("data.toCollection(mutableListOf())", "toCollection"),
    ("data.map { it.length }.toCollection(HashSet())", "toCollection"),
    ("freshList(data)", "freshList"),
    ("vowels().kind()", "kind"),
    ("mutableVowels().kind()", "kind"),
    ("defaultNames()", "defaultNames"),
    ("varied(n > 0)", "varied"),
    ("selectName(n>0)", "selectName"),
    ("guarded { 11L }", "guarded"),
    ("arrayOf(\"ok\").copyInto(arrayOfNulls<Any>(n))", "copyInto"),
    ("markerType(Marker::class)", "markerType"),
    ("asMarker(Marker::class.java)", "asMarker"),
    ("run block@{ return@block \"abc\" }", "run"),
    ("defaultReader()", "defaultReader"),
    ("fromCallback(Emitter()::emit)", "fromCallback"),
    ("fromClass(String::class)", "fromClass"),
    ("fromClass((s ?: \"ok\")::class)", "fromClass"),
    ("run { val f: (() -> String)? = { \"hi\" }; f!!() }", "run"),
    ("run { val x: Any = \"abc\"; (x as? String)?.length ?: 0 }", "run"),
    ("Thread().isDaemon", "isDaemon"),
    ("run { val x: Array<*> = arrayOf(n); x.get(0) }", "get"),
    ("run { val x: Array<*> = arrayOf(n); x.isEmpty() }", "isEmpty"),
    ("run { val x: Array<*> = arrayOf(n); x.first() }", "first"),
    ("run { val x: Array<*> = arrayOf(n); x[0] }", "[0]"),
    ("run { val x: Array<*> = arrayOf(n); x.size }", "size"),
    ("run { val x = n }", "run"),
    ("run { var k = 1; k = n }", "run"),
    ("run { for (s in data) { s.length } }", "run"),
    ("System.`in`", "`in`"),
    ("`when`(n)", "`when`"),
    ("run { data.forEach { it.trim() } }", "run"),
    ("if (n > 0) listOf(\"a\") else emptyList()", "emptyList"),
    ("if (n > 0) emptyList() else listOf(\"b\")", "emptyList"),
    ("if (n > 0) arrayOf<String?>(\"b\") else arrayOfNulls(n)", "arrayOfNulls"),
    ("if (n > 0) arrayOf<String?>(\"b\") else passArray(arrayOfNulls(n))", "passArray"),
    ("passArray(arrayOf(\"a\"))", "passArray"),
    ("Delegate<String>(n).values", "values"),
]
BAD = ["Delegate<String>(false)","passArray<String>(arrayOf(42))","`when`(\"oops\")","run { val x: Array<*> = arrayOf(n); x.set(0, n) }","run { val x: Array<*> = arrayOf(n); x[0] = n }","run { val x: Array<*> = arrayOf(n); x[0] = null }","markerType(NormalClass::class)","asMarker(NormalClass::class.java)","data.toCollection(ArrayList<Int>())","arrayOf(\"test\").copyInto(arrayOfNulls<Int>(2))","arr.extended(\"1\")","JvmRow(n, \"title\")","ArrayList<Int>().saveItems(data)","save(data,ArrayList<Int>())",
    's.length',
    'Word()[3]',
    'Word()+"hi"',
    'Box(data)[false]',
    'arr["x"]',
    '"a"[true]',
    'mapOf(1 to "x")[1].length',
    'mapOf(1 to "x")["k"]',
    'false in Box(data)',
    'Plain()[n]',
    'Plain() + n',
    'listOf<String>(null)',
    'onlyNonNull(null)',
    'onlyNonNull(s)',
    'onlyNonNull<String?>(null)',
    'itemsOf(1).first().toLong()',
    'maybeMap().getValue("test").first().plus(1)',
    'maybeList().get(0).length',
    '1 shl "test"',
    '"1" twiceWith 3',
    '"hi" welcome "you"',
    '1..false',
    'outputLength(::truth)',
    'outputLength("abc"::substring)',
    'arrayOf("test").fill(null)',
    'arrayOf<String?>(null).get(0).length',
    'listOf<String?>(s).first().length',
    'listOf<String?>(null).get(0).length',
    'arrayOfNulls<String>(1).itemZero().length',
    '"ok".doIndex(2) { x, y -> x }',
    '"ok".doScope { x:Int -> x }',
    'checkLength("ok") { length }',
    'checkLength("ok") { i -> "true" }',
    '"abc".doIndex("x") { this }',
    'with(data) { get("abc") }',
    'arrayOfNulls<String>(1).get(0).length',
    'listOf<Int>(true)',
    'arrayOf<Boolean>(2)',
    'byteArrayOf(-129)',
    'byteArrayOf(0x80)',
    'byteArrayOf(n)',
    'byteArrayOf(1L)',
    "byteArrayOf('a')",
    'shortArrayOf(32768)',
    'longArrayOf(n)',
    'IntArray("3")',
    'IntArray(2){ "str" }',
    'IntArray(3).get("x")',
    'arrayOfNulls<String>(false)',
    'arr.map { it + 1 }.get("idx")',
    'data.filter { it.length }',
    '"a".welcome(2)',
    's.welcome()',
    'data.get(true)',
    'arr.first(20)',
    'take(HashMap<String,Int>(),"bad")',
    'grouped(1,"str") { "bad" }',
    'grouped(1)',
    '1.checked()',
]
SIG = '(data: List<String>, arr: IntArray, s: String?, n:Int)'
URI = "file:///test/demo/Calls.kt"
LIB = "file:///test/demo/Extensions.kt"


def source(expressions):
    return "package demo\nclass Calls {\n" + "".join(
        f"  fun probe{i}{SIG} = {expr}\n" for i, expr in enumerate(expressions)) + "}\n"


def check(version, build):
    folder = ROOT / ("kotlin-" + version) / "calls"
    output = folder / "classes"
    output.mkdir(exist_ok=True, parents=True)
    lib, use, jar, invalid = [folder / x for x in ("Extensions.kt", "Calls.kt", "api.jar", "Bad.kt")]
    src = source(e for e, _ in CASES)
    bad = source(BAD)
    cp = get_cp("kotlin-" + version)
    if build:
        lib.write_text(API)
        use.write_text(src)
        invalid.write_text(bad)
        compile_source("kotlin", version, output, [lib, use])
        with ZipFile(jar,"w") as archive:
            for p in output.rglob("*"):
                if p.is_file() and not p.name.startswith("Calls"):
                    archive.write(p,p.relative_to(output))
        with ZipFile(folder / "api-sources.jar", "w") as archive:
            archive.write(lib,"demo/Extensions.kt")
        res = sp.run(["java", "-cp", cp, "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler",
                      "-no-reflect","-no-stdlib", "-classpath", os.pathsep.join([str(jar),cp]),
                      "-d",output,invalid],capture_output=True,text=True)
        (folder/"errors").write_text(res.stderr+res.stdout)
    assert lib.read_text() == API and use.read_text() == src and invalid.read_text() == bad
    lines = set(map(int,re.findall(r'Bad.kt:(\d+):',(folder/"errors").read_text())))
    assert lines == set(range(3,len(BAD)+3)), (version,lines)
    info = sp.check_output(["javap", "-v", "-classpath", output, "-public", "demo.Calls"], text=True)
    expected = {}
    for member in info.split("\n  public final ")[1:]:
        match = re.match(r"(.+?) probe(\d+)(?:-[^(]+)?\(", member)
        if match:
            # Exclude parameter annotations. Each test has a nullable input.
            result = member.split("RuntimeInvisibleParameterAnnotations:")[0]
            nullable = "org.jetbrains.annotations.Nullable" in result
            expected[int(match[2])] = match[1], nullable
    assert len(expected) == len(CASES), (len(expected), len(CASES))
    fail = 0
    for mode in ["live","binary"]:
        classpath = [p for p in cp.split(os.pathsep) if Path(p).name.startswith("kotlin-stdlib-")]
        if mode=="binary":
            classpath.append(str(jar))
        with Lsp(options={"classpath":classpath, "kotlinVersion":version}) as lsp:
            lsp.ready()
            if mode=="live":
                lsp.open(LIB,API)
                assert not (issues := lsp.diagnostics(LIB)), [(d["range"]["start"]["line"]+1, d["message"]) for d in issues]
            lsp.open(URI,src)
            issues = lsp.diagnostics(URI)
            if issues:
                print(version,mode,[(d['range']['start']['line']+1,d["message"]) for d in issues])
                fail += 1
            for i,(expr,name) in enumerate(CASES):
                value = lsp.call("javaLsp/resolve",at(URI,src,src.index(f"probe{i}{SIG} = ")+len(f"probe{i}{SIG} = ")+expr.rindex(name))) or {}
                ty = value.get("result","")
                # UInt is an inline class with int as its JVM representation.
                jvm = "int" if ty == "kotlin.UInt" else ty.rstrip("?").replace("?[]","[]")
                if ty.startswith("kotlin.Result<"):
                    jvm = "java.lang.Object"
                if ty == "int?":
                    jvm = "java.lang.Integer"
                # A non-null Unit expression in method return position compiles to void.
                if ty == "kotlin.Unit":
                    jvm = "void"
                if (jvm, ty.endswith("?")) != expected[i] or not value.get("precise") or not value.get("location"):
                    print(version,mode,expr,"expected",expected[i],"got",value)
                    fail += 1
            pos = src.index("Strings<Int>")
            resolved = lsp.call("javaLsp/resolve", at(URI,src,pos)) or {}
            loc = resolved.get("location") or {}
            if isinstance(loc,list):
                loc = loc[0]
            if (resolved.get("result") != "java.util.HashMap<java.lang.String, java.lang.Integer>"
                or loc.get("range",{}).get("start",{}).get("line") != API.splitlines().index("typealias Strings<T> = HashMap<String,T>")
                or not loc.get("uri","").endswith(".kt")):
                print(version,mode,"Strings alias",resolved)
                fail += 1
            inside = {"s.trim":"trim", "x.isNotEmpty":"isNotEmpty", "it.clean":"clean",
                      "doScope { length":"length", "doScope { this.trim":"trim",
                      "doIndex(1) { this.substring":"substring","with(data) { get":"get",
                      'with(listOf("a")) { first().length':"length"}
            for call, member in inside.items():
                offset = src.index(call)+call.rindex(member)
                value = lsp.call("javaLsp/resolve",at(URI,src,offset)) or {}
                if not value.get("location") or not value.get("precise"):
                    print("inside lambda",call,value)
                    fail += 1
            lsp.change(URI,bad,2)
            observed = {d["range"]["start"]["line"]+1 for d in lsp.diagnostics(URI)}
            if lines != observed:
                print(version, mode, "missing errors", lines-observed, "unexpected errors", observed-lines)
                fail += 1
    print(version,(len(CASES)+len(inside)+1)*2,"bindings",len(BAD)*2,"diagnostics",fail,"differences",flush=True)
    return fail


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--versions",nargs="*",default=KOTLIN)
    cli.add_argument("--build",action="store_true")
    options = cli.parse_args()
    raise SystemExit(bool(sum(check(v,options.build) for v in options.versions)))
