"""Cross-check Scala call shapes in source and bytecode, including mixed Java callers."""
from fixtures import ROOT, SCALA, get_cp
from mixed import compile_source
from lsp import Lsp, at
from pathlib import Path
import argparse
import os
import re
import subprocess as sp
import zipfile

API = """package demo
case class Box(label: String, id: Int)
object Box {
  def apply(label: String): Box = new Box(label, 0)
}
trait Scope {
  def scoped[T](text: String, quiet: Boolean = false)(value: => T): T = value
}
object Shared extends Scope
object Support {
  implicit class Label(val s: String) {
    def again(times: Int): String = s * times
    def twice: String = s + s
  }
  implicit class Counted[A](val items: List[A]) {
    def entry: A = items.head
  }
}
class Wrapped[T](val value:T) {
  def this(value:T, n:Int) = this(value)
}
case class Entry[A](name: String, data: A)
case class Outer(row: Box)
case class SeqRow(name: String, values: Int*)
object Email {
  def unapply(s:String):Option[(String, String)] = Some((s, s))
}
object Visible {
  def unapply(s:String):Boolean = s.nonEmpty
}
class Patterns {
  def maybe: Option[Box] = None
  def strings: List[String] = List("hi")
  def pairs: List[(String, Int)] = List(("x", 1))
  def maybeInt: Option[Int] = Some(1)
  def pair: (String, Int) = ("foo", 1)
  def wrap: Entry[Int] = Entry("t",1)
  def user: Any = "abc"
  def rows: List[Box] = List(Box("ok"))
}
trait Key[A] { def key(v:A): String }
object Key {
 implicit val intKey: Key[Int] = new Key[Int] { def key(v:Int): String = v.toString }
}
class Context {
 def first[A: Ordering](v:A): A = v
 def together[A: Ordering: Key, B](v:A, b:B): B = b
 def name[A: Key](v:A): String = implicitly[Key[A]].key(v)
 def copy[A: Key](v:A): String = name(v)
 def fallback[A: Key](v:A)(implicit ord: Ordering[A]): A = first(v)
 def orderTwo[A: Ordering, B: Ordering](a:A,b:B): B = first(b)
}
class LocalTypes {
  import java.util.List
  def javaItems: List[String] = null
}
class Defaults {
  def items: List[String] = List("abc")
  def show(text:String): String = text
  def show(n:Int): Int = n
  def touch():Unit = ()
  def use(first:Int=>Int, second:String=>String):String = second(first(5).toString)
  def ord[A: Ordering](v:A):A=v
  def separate(): (String, Int) = {
    touch()
    ("s", 1)
  }
}
class Score(val n: Int) {
  def ++(s: Score): Score = new Score(n + s.n)
  def ++(x: Int): Int = n + x
  def +:(s: String): String = s + n
  def ::(x: Int): Int = n + x
  def label(base: String, delta: Int): String = base + (n + delta)
  def each(f: Int => String): String = f(n)
}
class Boundaries {
  private[demo] def number: Int = 7
  private[demo] val text: String = "value"
  protected[demo] def count(s: String): Int = s.length
  private def hidden: Int = 0
}
class Child extends Boundaries
trait Data {
  val (title, n) = ("value",4)
  protected val (first, last) = if (n>0) ("hi", 1) else ("no",2)
  val Box(caption, size) = new Box("x", 5)
}
trait Link { def count: Int; val amount: Int }
class Base {
  def count:Int = 4
  val amount:Int = 5
}
class Fields extends Base with Link with Data {
  def text: String = first
  def length: Int = last
}
class Read(val value:String)
object Read {
  implicit def fromString(input:String):Read = new Read(input)
}
class Coercion {
  def accept(r: Read):String = r.value
  def bytes(b: Array[Byte]):Int = b.length
  def ints(b: Array[Int]):Int = b.length
  def zero(x: () => Unit): String = "ok"
  def effect(x: String => Unit): String = "ok"
  def later(x: => Unit): String = "ok"
  def big(x: BigInt): String = "ok"
}
class Hooks {
  def run(): Unit = ()
  def suffix(x: String)(): Unit = ()
  def getter: Unit = ()
  def count(): Int = 1
  def take(xs: Array[Byte]): String = "done"
  def read(action: () => Int): Int = action()
  def listen(action: () => Unit): String = "ok"
  def log: (=> String) => String = (x => x)
  def echo[A](xs: Array[A]): A = xs(0)
}
class Params {
 def opts(m:Map[String,String]):Int = m.size
 def dict(m:scala.collection.Map[String,String]):String = m.toString
 def generic[T](m:Map[String,T]):Int = m.size
 def keys(m:Set[String]):Int = m.size
 def values(xs:Array[String]):String=xs.mkString
 def echo[T](o:Option[T]):Int = o.size
}
object Keys {
 type Labels = Map[String,String]
 type Names[A] = List[A]
 type Key = Int
 private type Private = Long
}
package object levels {
 type Level = Long
 case class Point(at: Int)
}
class UserKeys {
 def labels(xs:Keys.Labels):Int = xs.size
 def number(x:Keys.Key):String = x.toString
 def seq(xs:Keys.Names[String]):String=xs.head
 def level(x:levels.Level):String=x.toString
 def point(x:levels.Point):Int=x.at
}
trait Samples[+A] { def current: A }
trait IsReady { def ready(): Boolean }
trait Stats[A] { this: Samples[A] =>
  def item = current
  def saved = this.current
}
trait Names { self: Samples[String] with IsReady =>
  def title = self.current
  def accepted = self.ready()
}
class WordList extends Samples[String] with Stats[String] with IsReady with Names {
  def current: String = "value"
  def ready(): Boolean = true
}
object Source {
  type Provider[+V] = Samples[V]
  def keep[A](x:A) = x
  def words: Provider[String] = new WordList
}
trait TwinKey[A] { def key: A; def repeat: this.type = this }
trait Width { def width:Int }
class Both extends TwinKey[String] with Width {
  def key:String = ""
  def width:Int = 0
  def extra:Int = 42
}
class Pairing {
  def mix: TwinKey[String] with Width = new Both
  def first(x:TwinKey[String] with Width):String = x.key.trim
  def other(x:TwinKey[String] with Width):Int = x.width
  def only(x:Width):Int=x.width
}
class Family[A](val item:A)
object Family {
  implicit def richer[A](x:Family[A]): Richer[A] = new Richer(x.item)
}
class Richer[A](val item:A) {
  def fetched:A=item
}
class ChildFamily extends Family[String]("ok") {
  def update():this.type = this
}
object Chain {
  def update():this.type = this
  def end: Int = 0
}
trait Convert[-A, B] { def convert(a:A): B }
object Convert {
 implicit val primitive: Convert[Int, String] = null
 implicit val wrapper: Convert[java.lang.Integer, Int] = null
}
object Alternate {
 implicit val localConvert: Convert[Int, Int] = null
}
class Codec {
 def convert[A, B](a:A)(implicit cv: Convert[A, B]): B = cv.convert(a)
 def boxed: java.lang.Integer = null
 def expectInts(data: List[Int]): Int = 0
 def expectLongs(data: List[Long]): Long = 1L
 def boxedList(data: List[java.lang.Integer]): String = ""
}
trait Lift[A, B]
trait Lowest {
  implicit def oldest[A]:Lift[A, Long] = null
}
trait General extends Lowest {
  implicit def middle[A]:Lift[A, Int] = null
}
object Lift extends General {
  implicit val best: Lift[String,String] = null
}
class Compound {
  def identify[A, B](s:A)(implicit out:Lift[A,B]):B=throw new Exception
}
class Proc {
  def build[R](f:()=>R):Int=0
  def build[A,R](f:A=>R):String=""
  def build[A,B,R](f:(A,B)=>R):Long=0L
  def run[A,B](f:A=>B):B=throw new Exception()
  def both[A](f:(A,A)=>A):A=throw new Exception()
  def pair[Y](f:((String,Int))=>Y):Y=throw new Exception()
  def on[X](f: List[X] => X):X=throw new Exception()
}
object Nest {
    trait Parent { def render(i:Int):String = i.toString }
}
object Helper extends Nest.Parent
class Services[T] { def echo(v:T):T=v }
object Services extends Services[String]
trait Origin { def child:AnyRef = "" }
trait Override extends Origin { override def child:String = "" }
trait OtherPath extends Origin
class Diamond extends Override with OtherPath
object Codes {
  object Parts {
    def unapply(s:String): Option[(Int, Int)] = Some((1,2))
    def sum(items: List[Int], start:Int=1):Int = items.sum + start
  }
  object Nested {object Parts {
    def unapply(s:String): Option[(String, String)] = Some((s,s))
  }}
}
class Directory {
  class Child { def title: String = "value" }
}
class Catalog {
  val title: String = "value"
  def read(id: Int):String = title
  object Parts {
    def unapply(s:String):Option[(Int,String)] = Some((1,s))
  }
}
class Session(val catalog:Catalog)
object Ahead { def named(x:String):Ahead = Ahead(x) }
case class Ahead(label:String)
trait FieldTypes { type PairView = (String, Int) }
class Shelf { class Item { def text:String = "x" } }
trait Plan { def serial:String }
case class InputPlan(serial:String) extends Plan
case class OutputPlan(serial:String) extends Plan
package domain.world {
  case class Event(label:String)
}
package `type` { class Path { def label:String="x" } }
trait Root
trait Middle { def value:String="x" }
trait Last
trait Evidence[A]
trait ParentMarker
class MarkerChild extends ParentMarker
object ParentMarker {
  implicit val childMarker: Evidence[MarkerChild] = new Evidence[MarkerChild] {}
}
class ViaParent {
  def read(v:MarkerChild)(implicit ev:Evidence[MarkerChild]):String="result"
}
trait Emit[F[_,_]] { def emit[A,B](a:A,b:B): F[A,B] }
trait EmitPairs extends Emit[({ type P[X,Y] = List[(Y,X)] })#P]
trait EmitMixed[X] extends Emit[({ type P[X,Y] = Option[(X,Y)] })#P]
trait LogBase {
  implicit class LogPrefix(val sc:StringContext) {
    def stamp(args: Any*):String = sc.s(args:_*)
  }
}
trait LogParent extends LogBase
class Decorator[A](val pair:(String,A)) extends AnyVal {
  def label:String = pair._1
}
trait TextMode {
  implicit class TextHelpers(val s:String) {
    def decorate:String = s
  }
  implicit def int2text(v:Int):String = v.toString
  implicit def pair2decorator[A](v:(String,A))(implicit ev:A => String):Decorator[A] = new Decorator(v)
  def prove[A](v:A)(implicit ev:A => String):String = ev(v)
}
object TextMode extends TextMode
class LazyText
object LazyText {
  implicit def from(x: => DecoratedText):LazyText = new LazyText
  def write(v:LazyText):String = ""
}
class DecoratedText
package selectors {
  class ContextValue(val number:Int)
}
package object selectors {
  implicit class ContextOps(val v:ContextValue) {
    def selected:String = v.number.toString
  }
}
object Adapt {
  def takeShort(n:Short):Int = 1
  def takeChar(n:Char):String = ""
  def takePair(p:(Int,String)):String = p._2
}
class Envelope[A](val value:A)
class Detail[A] { def detail: String = "" }
trait MoreDetails {
  implicit def detailOf[A](x:Envelope[A]):Detail[A] = new Detail[A]
}
object Converters extends MoreDetails
object Stages extends Enumeration {
  val named = Value("start")
  def custom(i:Int):Value = Value(i, "custom")
  def sizeOf(xs:Array[_]):Int = xs.length
}
class Broad
class Narrow extends Broad
class Appended[+A](xs: List[A], val last:A)
class Cell[T](val value:T)
object Widen {
  def prepend[T](value:T, xs:List[T]):List[T] = value::xs
  def exact[T](xs:List[T]):List[T]=xs
  def strict[T](cell:Cell[T], value:T):T=value
}
class Lifted[A] {
  def add[B >: A](xs:List[A],v:B) = new Appended(xs,v)
  def pair[B >: A](xs:List[(String,A)],v:(String,B)) = new Appended(xs,v)
  def front[B >: A](v:A,ys:List[B]) = Widen.prepend(v,ys)
  def chars[B >: Char](x:List[Char]) = Widen.exact[B](x)
}
object Over {
  def lookup[K,V](m:java.util.Map[K,V],key:String):Boolean = m.containsKey(key)
  def lookup(m:scala.collection.Map[String,Int],key:String="a"):Int = m.getOrElse(key,0)
  def read(value:Int,item:Int):String = ""
  def read(value:String, item:Int = 0):Char = value.charAt(item)
}
object Initial {
  type ToText[A] = A => String
}
object Redirect {
  type RenderNumber = Initial.ToText[Int]
  def many(values:Array[Any]):Int = values.length
}
class AllValues(val data:Array[Any])
class Runner[A] {
  case class Tick(label: A, retries: Int = 1)
  case class Steps(name: String, items: A*)
}
class StringRunner extends Runner[String]
class Predicate {
  def &&(other: Predicate): Predicate = this
  def ||(other: Predicate): Predicate = this
  def <(threshold: Int): Predicate = this
  def >=(threshold: Int): Predicate = this
  def sql: String = "ok"
}
package object conditions {
  trait Ops {
    implicit class Enriched(p:Predicate) {
      def and(q:Predicate): Predicate = p
      def <>(q:Int): Predicate = p
    }
  }
  object expressions extends Ops
}
class Feature
object Feature { def apply(s: String): Feature = new Feature }
object Hint
trait AddBuilders {
  implicit class MoreFeature(f:Feature.type) {
    def apply(n: Int):Feature = new Feature
    def parse(n: Int):Feature = new Feature
    def parse(n: String):Feature = new Feature
  }
  implicit class MoreHint(f:Hint.type) {
    def apply(n: Int):Feature = new Feature
  }
}
object Builders extends AddBuilders
abstract class Renderable
trait Frame extends Renderable { def aspect: Int = 1 }
case class Sized(size:Int) extends Renderable with Frame
case object Auto extends Renderable with Frame
class Tasks {
  def ints: List[Int] = List(1)
  def boxed: List[java.lang.Integer] = List(java.lang.Integer.valueOf(1))
  def data: Array[Int] = Array(1)
  def boxedData: Array[java.lang.Integer] = Array(java.lang.Integer.valueOf(1))
  def combine(f: (Int, Int) => Int): Int = f(1, 2)
  def entries(f: ((String, Int)) => String): String = f(("x", 1))
  def answer(f: String => Int): Int = f("x")
  def later(value: => String): String = value
  def sum(values: Int*): Int = values.sum
  def concat(head: String, tail: String*): String = head + tail.mkString
  def both(prefix: String)(text: => String): String = prefix + text
  def transform[T](values: T*)(f: T => Int): Int = values.map(f).sum
  def choose(i: Int = 0)(text: String = ""): String = text + i
  def split(value: String, by: Char = ' '): String = value
  def split(value: Int, by: Int): Int = value + by
  def say(text: String): String = text
  def say(n: Int): Int = n
}
"""
CASES = [
    ('r.ints.head','head'), ('r.boxed.head','head'),
    ('r.data(0)','data'), ('r.boxedData(0)','boxedData'),
    ('r.later("ok")', "later"), ('r.sum(1,2,3)', "sum"), ("r.sum()", "sum"),
    ('r.concat("a", "b", "c")', "concat"), ('r.concat("a")', "concat"),
    ('r.both("first") { "second" }', "both"),
    ('r.transform("hi","b") { s => s.length }', "transform"),
    ('r.choose()(text="ok")', "choose"),
    ('r.split(by=2, value=42)', "split"), ('r.split(value="a b")', "split"),
    ('Box("new")', "Box"), ('Box("new", 1)', "Box"),
    ('r.say(s"Hi ${r.sum(1,2)}")', "say"),
    ('r.say(s"first $r" + s"last ${r.sum(1)}")', "say"),
    ('r.combine(_ + _)', 'combine'), ('r.combine((a,b) => a*b)', 'combine'),
    ('r.answer(_ => 5)', 'answer'),
    ('r.entries { case (s, n) => s + n }', 'entries'),
    ('Shared.scoped("data") { "ready" }', 'scoped'),
    ('{ import Support._; "abc".again(2) }','again'),
    ('{ import Support._; "abc".twice }','twice'),
    ('{ import Support._; List("x").entry }','entry'),
    ('r.say("hi")', "say"), ('r.say(34)', "say"),
    ('scala.util.Try("test").getOrElse("other")', "getOrElse"),
    ('scala.util.Try(5).getOrElse(0)', "getOrElse"),
    ("Box(\"x\", 1) match {case Box(name, id) => name.trim()}", "trim"),
    ("Box(\"x\", 2) match {case Box(name, id) => id}", "id"),
    ("(new Patterns).maybe match {case Some(Box(label,id)) => label;case _ => \"\"}", "label"),
    ("(new Patterns).maybe match {case Some(b @ Box(label,id)) => b.id;case _ => 0}", "id"),
    ("(new Patterns).maybeInt match {case Some(number) => number;case _ => 0}", "number"),
    ("(new Patterns).strings match {case head :: tail => head.trim;case _ => \"\"}", "trim"),
    ("(new Patterns).pair match {case (foo,num)=>foo.trim}", "trim"),
    ("(new Patterns).pairs.map {case (key, n) => key.length}.head", "head"),
    ("(new Patterns).rows.map {case Box(a,b) => a.length}.head", "head"),
    ("(new Patterns).rows.collect {case Box(a,b) if b > 0 => a.trim}.head", "head"),
    ("(new Patterns).user match {case txt: String => txt.length;case _=>0}", "length"),
    ("(new Patterns).wrap match {case Entry(_, data) => data}", "data"),
    ("(new Patterns).strings match {case List(a,_) => a; case _=>\"\"}", "a;"),
    ("{ val Box(a,b) = Box(\"x\", 1); a }", "a }"),
    ("{ val (foo, num) = (new Patterns).pair; num }", "num"),
    ("\"user@test\" match {case Email(a,b) => b.trim;case _=>\"\"}", "trim"),
    ("(new Patterns).strings match { case List(head, _*) => head; case _=>\"\"}", "head;"),
    ("(new Context).first(\"a\")", "first"),
    ("(new Context).first(42)", "first"),
    ("(new Context).together(5, \"ok\")", "together"),
    ("(new Context).name(10)", "name"),
    ("(new Context).copy(10)", "copy"),
    ("(new Context).fallback(10)", "fallback"),
    ("(new Context).orderTwo(\"s\", 10)", "orderTwo"),
    ("Array.empty[Int]", "empty"),
    ("Array.empty[String]", "empty"),
    ("Array.fill[Int](1)(3)", "fill"),
    ("Array(\"abc\").head", "head"),
    ("List(\"abc\").map(_.length).head", "head"),
    ("List(1).sorted.head", "head"),
    ("List(\"x\").map(_.substring(0)).head", "head"),
    ("List(\"hi\").map(r.say(_)).head", "head"),
    ("List(5).map(r.say(_)).head", "head"),
    ("List(\"hi\").map(r.split(_, 'x')).head", "head"),
    ("List(5).map(r.split(_, 2)).head", "head"),
    ("List(\"hi\").map(r.split(_, 'x').length).head", "head"),
    ("List(\"hi\").map(r.split(_:String, 'x')).head", "head"),
    ("List(\"hi\").map(r.say _).head", "head"),
    ("List(\"hi\").map(r.say).head", "head"),
    ("List(5).foldLeft(1)(r.split(_, _))", "foldLeft"),
    ("List(\"a\").map {r.say(_)}.head", "head"),
    ("List(5).map((_, \"hello\")).head._1", "_1"),
    ("List(5).map((_, 1)).head._2", "_2"),
    ("List(List(1)).map(_.map(_.toString)).head.head", "head"),
    ("List(\"a\").map((_:String).length).head", "head"),
    ("r.combine(r.split(_, _))", "combine"),
    ("r.combine(_+_)", "combine"),
    ("List(\"a\").map(r.say(_).length).head", "head"),
    ("List(\"a\").map(_.substring(1)).head", "head"),
    ("(new LocalTypes).javaItems.get(0)", "get"),
    ("(new Defaults).items.head", "head"),
    ("(new Defaults).separate()._1", "_1"),
    ("(new Defaults).use(r.say(_), r.say(_))", "use"),
    ("{import java.util.List; val l:List[String] = null; l.get(0)}", "get"),
    ("{import java.util.{List=>JList}; val l:JList[String]=null; l.get(0)}", "get"),
    ("{import java.{util=>u}; val l:u.List[String]=null; l.get(0)}", "get"),
    ("{import scala.collection.mutable._; val m:Map[Int, String]=null; m.put(1,\"x\").get}", "get"),
    ("{import scala.collection.mutable.Map; val m:Map[Int, String]=null; m.put(1,\"x\").get}", "get"),
    ("{val x:Iterable[Int]=null; x.iterator.next()}", "next"),
    ("{val xs:IndexedSeq[String]=null; xs.head}", "head"),
    ("{val n:BigInt=null; n.intValue}", "intValue"),
    ("{val xs:Iterable[Int]=null; xs.map(_.toString).head}", "head"),
    ("Right(\"ok\").toOption.get", "get"),
    ("{ val r = new StringBuilder; r.append(1).length }", "length"),
    ("{import java.util.List; val l:List[String] = null; l.size()}", "size"),
    ("{val l:List[Int]=null; l.head}", "head"),
    ("{val p:Range=null; p.start}", "start"),
    ("List(1).map((s:Int)=> s.toString).head", "head"),
    ("List(1,2).flatMap(x=>Some(x.toString)).head", "head"),
    ("List(1,2).flatMap(x=>Option(x.toString)).head", "head"),
    ("Option(1).flatMap(x=>Some(x+1)).get", "get"),
    ("List(1,2).flatMap(x=>List(x.toString)).head", "head"),
    ("List(1,2).flatMap(x=>Array(x.toString)).head", "head"),
    ("Array(1,2).flatMap(x=>List(x.toString)).head", "head"),
    ("List(1,2).map(x=>Some(x)).flatten.head", "head"),
    ("List(Option(\"x\"),Some(\"y\")).flatten.head", "head"),
    ("List(\"a\", \"b\").zipWithIndex.map{case (s,i)=>s.length+i}.head", "head"),
    ("List(\"a\", \"bb\").map(x=>x->x.length).toMap.apply(\"a\")", "apply"),
    ("Map(\"a\" -> 1, \"b\" -> 2).get(\"b\").get", "get"),
    ("Map(\"a\" -> 1, \"b\" -> 2).apply(\"a\")", "apply"),
    ("List(1,2L,3).head", "head"),
    ("List(1L,2,3).head", "head"),
    ("List(1.0,2,3).head", "head"),
    ("List(List(1), Nil).head.head", "head"),
    ("List(Some(1), None).head.get", "get"),
    ("List(None, Some(1)).head.get", "get"),
    ("List(\"ok\", null).head", "head"),
    ("List(null, \"ok\").head", "head"),
    ("List(1).map(Option(_)).head.get", "get"),
    ("List(1).map(_.toString).flatMap(_.toCharArray).head", "head"),
    ("List(1).map(_.toString).flatMap(_.toList).head", "head"),
    ("r say 123", "say"),
    ("r say \"hi\"", "say"),
    ("r split (3,1)", "split"),
    ("r sum (1,2,3)", "sum"),
    ("r concat (\"abc\",\"def\")", "concat"),
    ("(1 until 3).start", "start"),
    ("(1 to 5).start", "start"),
    ("1 max 2", "max"),
    ("1 < 3", "<"),
    ("1+3", "+"),
    ("\"abc\" eq null", "eq"),
    ("\"abc\" ne null", "ne"),
    ("(2 :: r.ints).head", "head"),
    ("r.ints.::(12).head", "head"),
    ("(r.ints :+ 2).last", "last"),
    ("(r.ints ++ List(3)).head", "head"),
    ("(List(\"hi\") map (_.trim)).head", "head"),
    ("(List(\"a\") map (_.length)).head", "head"),
    ("(0 until 3 map { i=>i.toString }).head", "head"),
    ("(\"abc\" -> 42)._2", "_2"),
    ("\"s\".asInstanceOf[String]", "asInstanceOf"),
    ("\"s\".isInstanceOf[String]", "isInstanceOf"),
    ("r.synchronized { 123 }", "synchronized"),
    ("r.synchronized(\"a\")", "synchronized"),
    ("assert(3>0,\"bad\")", "assert"),
    ("require(3>0)", "require"),
    ("r.data.apply(0)", "apply"),
    ("r.data.length", "length"),
    ("\"123\".toInt", "toInt"),
    ("1.toLong", "toLong"),
    ("implicitly[Ordering[Int]].max(2, 5)", "max"),
    ("new Score(2) ++ 3", "++"),
    ("(new Score(2) ++ new Score(3)).n", "n"),
    ("\"s\" +: new Score(2)", "+:"),
    ("3 :: new Score(2)", "::"),
    ("new Score(2) label (\"hi\", 3)", "label"),
    ("new Score(2) each (_.toString)", "each"),
    ("{ import scala.collection.JavaConverters._; val j=new java.util.ArrayList[String](); j.asScala.head }", "head"),
    ("{import scala.collection.JavaConverters._; val j:java.util.List[String]=null; j.asScala.head }", "head"),
    ("{import scala.collection.JavaConverters._; val j:java.util.Map[String,Int]=null; j.asScala.get(\"a\").get }", "get"),
    ("{import scala.collection.JavaConverters._; List(\"a\").asJava.get(0) }", "get"),
    ("{import scala.collection.JavaConverters._; val a:Seq[Int]=r.ints; a.asJava.get(0) }", "get"),
    ("{import scala.collection.JavaConverters._; val a:java.util.Iterator[String]=null; a.asScala.next() }", "next"),
    ("{import scala.collection.JavaConverters._; val a:java.util.Map[String,String]=null; a.asScala.toMap.get(\"name\").get }", "get"),
    ("{import scala.collection.JavaConverters._; val a:java.util.List[String]=null; a.asScala.map(_.trim).toSeq.head }", "head"),
    ("{ import scala.collection.JavaConverters._; List(\"a\").asJava.asScala.head }", "head"),
    ("{val a:Array[String]=Array(\"abc\"); (a ++ a).head}", "head"),
    ("{val a:Map[String,String]=Map(\"abc\"->\"hi\"); (a ++ a).head._2}", "_2"),
    ("{val a:Seq[String]=List(\"hi\"); (\"abc\" +: a).head}", "head"),
    ("{val h = if (r.sum(2)>0) \"abc\" else \"abc\";h.trim}", "trim"),
    ("{val b = r.sum(2) match {case 1 => \"one\"; case _ => \"no\"}; b.trim}", "trim"),
    ("{val d = Option(r.sum(2)).orElse { if(r.sum(2)>1) Some(r.sum(2)) else None }; d.get}", "get"),
    ("(for (f<-r.ints; if f>0) yield f.toString).head", "head"),
    ("{ val x=for (f<-r.ints; if f>0) yield f.toString; x.head }", "head"),
    ("{ val x = {val st=r.sum(2).toString; st.trim}; x.length}", "length"),
    ("r.ints.map { i => val txt=i.toString; txt.trim }.head", "head"),
    ("r.ints.map(a=> {val x = a.toString; x}).head", "head"),
    ("Option(r.sum(2)).getOrElse { throw new Exception() }", "getOrElse"),
    ("Option(r.sum(2)).orElse { val a=2; Some(a) }.get", "get"),
    ("Option(r.sum(2)).map { x => if(x>0) x.toString else \"\" }.get", "get"),
    ("r.ints.map { x => x match {case 1 => \"one\"; case _ => x.toString} }.head", "head"),
    ("r.ints.map { case 1=> \"one\"; case n=>n.toString }.head", "head"),
    ("(r.ints map { case x=>x.toString }).head", "head"),
    ("{val x= if(r.sum(2)>0) Option(\"abc\") else None; x.get}", "get"),
    ("{val x = if(r.sum(2)>0) Some(\"abc\") else None; x.get}", "get"),
    ("math.max(1,2)", "max"),
    ("scala.math.min(1L,2L)", "min"),
    ("{import scala.math._; abs(-4)}", "abs"),
    ("{import scala.math.{abs=>magnitude}; magnitude(-4.2)}", "magnitude"),
    ("scala.math.floor(1.5)", "floor"),
    ("r.ints.filter(_>0).map(_.toString).head", "head"),
    ("r.data.filter(_>0).map(_.toString).head", "head"),
    ("{val xs:Seq[String]=List(\"a\"); (\"a\" +: xs).map(_.trim).head}", "head"),
    ("new Boundaries().number", "number"),
    ("new Boundaries().text", "text"),
    ("new Boundaries().count(\"abc\")", "count"),
    ("new Child().number", "number"),
    ("{def local(x:Int):String=x.toString; local(1)}", "local(1)"),
    ("{def local(x:Int)=x.toString; local(2)}", "local(2)"),
    ("{def f(x:Int):String = x.toString; r.ints.map(f).head}", "head"),
    ("{def f(x:Int)=x.toString; r.ints.map(f).head}", "head"),
    ("{def f(x:Int):Int=x; {def f(x:Int):String=x.toString; f(1)}}", "f(1)"),
    ("{def odd(x:Int):Boolean=x>0 && even(x-1); def even(x:Int):Boolean = !odd(x); even(3)}","even(3)"),
    ("{def f(n:Int):Int=if (n==0) 0 else f(n-1); f(2)}", "f(n-1)"),
    ("new Fields().title", "title"),
    ("new Fields().n", "n"),
    ("new Fields().count", "count"),
    ("new Fields().amount", "amount"),
    ("new Fields().caption", "caption"),
    ("new Fields().size", "size"),
    ("new Fields().text", "text"),
    ("new Fields().length", "length"),
    ("{val f=(s:String)=>s.trim; f(\"abc\")}", "f(\"abc\")"),
    ("{val fn= (s:String,n:Int)=>s.length+n; fn(\"ab\",3)}", "fn(\"ab\""),
    ("{val fn=()=>5; fn()}", "fn()"),
    ("{val fn=math.sin _; fn(3)}", "fn(3)"),
    ("{val fn=if (r.ints.isEmpty) (n:Int)=>n.toString else (x:Int)=>\"\"; fn(2)}", "fn(2)"),
    ("{val fn=if (r.ints.isEmpty) math.sin _ else (x:Double)=>x; fn(2.0)}", "fn(2"),
    ("(new Coercion).accept(\"text\")", "accept"),
    ("(new Coercion).bytes(new Array[Byte](16))", "bytes"),
    ("(new Coercion).ints(new Array[Int](16))", "ints"),
    ("{val fn: () => Unit = () => println(\"x\"); (new Coercion).zero(fn)}", "zero"),
    ("{val fn: String => Unit = println(_); (new Coercion).effect(fn)}", "effect"),
    ("(new Coercion).later(println(2))", "later"),
    ("(new Coercion).big(1)", "big"),
    ("(new Coercion).big(1L)", "big"),
    ("(BigInt(1) * 2).toString", "toString"),
    ("{val output = new java.io.ByteArrayOutputStream(); output.write(new Array[Byte](16)) ; output.size()}", "size"),
    ("{val h=new Hooks; h.listen(h.run)}", "listen"),
    ("{val h=new Hooks; h.read(h.count)}", "read"),
    ("{val h=new Hooks; h.listen(h.suffix(\"x\"))}", "listen"),
    ("{val h=new Hooks; h.echo(new Array[Byte](1))}", "echo"),
    ("{val h=new Hooks; h.echo(new Array[Int](1))}", "echo"),
    ("{val emit: ( => String) => String = x => x; emit(\"ok\").trim}", "trim"),
    ("{val h=new Hooks; h.log(\"event\").trim}", "trim"),
    ("(new Params).opts(Map.empty)", "opts"),
    ("(new Params).opts(Map())", "opts"),
    ("(new Params).dict(Map.empty)", "dict"),
    ("(new Params).generic[Int](Map.empty)", "generic"),
    ("(new Params).keys(Set.empty)", "keys"),
    ("(new Params).values(Array.empty)", "values"),
    ("{val m:Map[Int,String]=Map.empty; m.size}", "size"),
    ("(new Params).echo(None)", "echo"),
    ("{val ord:Ordering[String]=Ordering.by(_.length);ord.compare(\"x\",\"y\")}", "length"),
    ("{val ord:Ordering[String]=1 match {case 1 => Ordering.by(_.length); case _=>Ordering.by(_.hashCode)}; ord.compare(\"x\",\"y\")}", "compare"),
    ("{val ord:Ordering[String]=if (r.ints.isEmpty) Ordering.by(_.length) else Ordering.by(_.hashCode); ord.compare(\"x\",\"y\")}", "compare"),
    ("(new Params).values(Array())", "values"),
    ("{val m:scala.collection.mutable.Map[String,String]=scala.collection.mutable.Map.empty; m.size}", "size"),
    ("(new UserKeys).labels(Map(\"one\"->\"hi\"))", "labels"),
    ("(new UserKeys).number(4)", "number"),
    ("(new UserKeys).seq(List(\"hi\"))", "seq"),
    ("{import demo.Keys.Labels; val labels:Labels=Map(\"abc\"->\"ok\");labels.size}", "size"),
    ("{import demo.Keys.{Labels=>Table}; val labels:Table=Map(\"abc\"->\"ok\");labels.size}", "size"),
    ("{import demo.Keys._; val xs:Names[String]=List(\"hi\");xs.head}", "head"),
    ("{val xs: Keys.Names[String]=List(\"hi\");xs.head}", "head"),
    ("{import demo.Keys.Key; val x: Key=2; x.toString}", "toString"),
    ("{import demo.levels.Level; val x:Level=2L; (new UserKeys).level(x)}", "level"),
    ("(new UserKeys).level(42L)", "level"),
    ("{import demo.levels.Point; val p: Point = null; (new UserKeys).point(p)}", "point"),
    ("{val p:demo.levels.Point=null; p.at}", "at"),
    ("new WordList().item", "item"),
    ("new WordList().saved", "saved"),
    ("new WordList().title", "title"),
    ("new WordList().accepted", "accepted"),
    ("Source.words.current", "current"),
    ("Source.keep(\"fixed\")", "keep"),
    ("Source.keep(12)", "keep"),
    ("{val fn:(Tasks,Int)=>Int = r.ints.size match {case 1 => (t,n) => t.data.length + n; case _ => (t,n) => t.ints.size};fn(r,0)}", "size"),
    ("{val fn:(Int,String)=>String = if (true) (n,s) => s.trim else (n,s) => n.toString; fn(3,\"a\")}", "trim"),
    ("{val fn:String=>String = x=>x.trim; fn(\" x \")}", "trim"),
    ("new Pairing().mix.width", "width"),
    ("new Pairing().mix.key.trim", "trim"),
    ("new Pairing().other(new Both())", "other"),
    ("new Pairing().only(new Pairing().mix)", "only"),
    ("new Both().repeat.extra", "extra"),
    ("new Both().repeat.key.length", "length"),
    ("new Both().repeat.width", "width"),
    ("{val pair:TwinKey[String] with Width=new Both(); pair.repeat.width}", "width"),
    ("new ChildFamily().update().fetched.trim", "trim"),
    ("new ChildFamily().fetched", "fetched"),
    ("Chain.update().end", "end"),
    ("{def sized[A <: Width](x:A) = x.width; sized(new Both())}", "width"),
    ("{def indexed[A <: TwinKey[String] with Width](x:A) = x.key.trim; indexed(new Both())}", "trim"),
    ("{def indexed[A <: TwinKey[String] with Width](x:A) = new Pairing().first(x); indexed(new Both())}", "first"),
    ("{def view[A <: Width, B <: TwinKey[A]](x:B)=x.key.width; 1}", "width"),
    ("new Codec().convert(1)", "convert"),
    ("new Codec().convert(new Codec().boxed)", "convert"),
    ("{import Alternate._; new Codec().convert(1)}", "convert"),
    ("{implicit val cv: Convert[Int, Int] = null; new Codec().convert(1)}", "convert"),
    ("{implicit val cv: Convert[String, Int]=null; new Codec().convert(\"help\")}", "convert"),
    ("{def pass[A,Out](a:A)(implicit v:Convert[A,Out])=new Codec().convert(a); pass(1)}", "pass(1)"),
    ("{def local(implicit v:Convert[String, String])=new Codec().convert(\"alpha\"); local(null)}", "convert"),
    ("{def check[F[X] <: List[X]](f:F[String])=f.head.trim; \"abc\"}", "trim"),
    ("new Codec().expectLongs(List(1,2))", "expectLongs"),
    ("new Codec().boxedList(List(1,2))", "boxedList"),
    ("{def num(x:Option[Long]):Long=0L; num(Some(r.sum(1,2)))}", "num(Some"),
    ("{def num(x:(Long,Long)):Long=x._2; num((1L,1))}", "num(("),
    ("{def num(x:(Long,Long)):Long=x._2; num(1L -> 1)}", "num(1"),
    ("new Compound().identify(\"hi\")", "identify"),
    ("new Compound().identify(42)", "identify"),
    ("{implicit val key:Lift[Int,String]=null;new Compound().identify(1)}", "identify"),
    ("{def pass[Out](cv:Convert[String,Out]):Out={implicit val enc=cv; new Codec().convert(\"x\")}; pass[Int](null)}", "pass[Int]"),
    ("{def step(f:Int => Iterator[(Long, String)]):Long=1L; step(i => Iterator((i,\"a\")))}", "step(i"),
    ("{def step(f:Int => Iterator[(Long, String)]):Long=1L; step{i => val n=i; Iterator((n,\"a\"))}}", "step{"),
    ("new Proc().build{ (stratum:Any,x:Double) => x < 42.0 }", "build"),
    ("new Proc().build { (num:Int) => num+1 }", "build"),
    ("new Proc().run((s:String)=>s.trim)", "run"),
    ("new Proc().run{ (s: String)=>s.length }", "run"),
    ("new Proc().both{(x:Int,y:Int)=>x+y}", "both"),
    ("new Proc().on{ (xs:List[String]) => xs.head }", "on"),
    ("Helper.render(1)", "render"),
    ("Services.echo(\"hi\")", "echo"),
    ("(new Diamond).child", "child"),
    ("Helper.asInstanceOf[Nest.Parent]", "asInstanceOf"),
    ("Helper.isInstanceOf[Nest.Parent]", "isInstanceOf"),
    ("Helper.synchronized { 123 }", "synchronized"),
    ("{ val first, last = \"ok\"; last.trim }", "trim"),
    ("{var x,y=0; def bump(n:Int)=x = n; bump(2)}", "bump"),
    ("{ val pair = \"(.*),(.*)\".r; \"a,b\" match { case pair(first,last) => last.trim } }", "trim"),
    ("{val x=\"ok\"; s\"$x\"}", "x\""),
    ("r.##", "##"),
    ("List(1).##", "##"),
    ("r.hashCode()", "hashCode"),
    ("{def use[A](x:A)(implicit ev:A <:< List[String]) = x.head.trim; \"\"}", "trim"),
    ("{def use[A](x:A)(implicit ev:A =:= List[String]) = x.head.trim; \"\"}", "trim"),
    ("{def use[A,F[X] <: List[X]](x:A)(implicit ev:A <:< F[String]) = x.head.trim; \"\"}", "trim"),
    ("{def use[A](x:A)(implicit ev: <:<[A, List[String]]) = x.head.trim; \"\"}", "trim"),
    ("{def use[A](x:A)(implicit ev:A <:< List[String]) = x.head; use(List(\"x\"))}", "use(List"),
    ("{val ref = new java.util.concurrent.atomic.AtomicReference(List(\"x\")) with Runnable {def run():Unit=()}; ref.get().head.trim}", "trim"),
    ("{val ref = new java.util.concurrent.atomic.AtomicReference(List(\"x\")) with Runnable {def run():Unit={getAndSet(null).head.trim;()}}; \"\"}", "trim"),
    ("{class Parent[A](val item:A); val ref = new Parent(\"x\") { def advance=item.trim };ref.item.trim}", "item.trim"),
    ("{class Parent[A](val item:A); val ref = new Parent(\"x\") { def advance=this.item.trim };\"\"}", "trim"),
    ("{class Parent[A](val item:A); val ref = new Parent(\"x\") { def advance = item.trim };\"\"}", "trim"),
    ("new java.util.concurrent.atomic.AtomicReference(\"x\"){}.get().trim", "trim"),
    ("{class Read[A](a:A){def apply(i:Int):A=a; def sample=this(1)}; new Read(\"x\").sample}", "sample}"),
    ("{class Read(a:String){def apply(i:Int):String=a; def sample=this(1)}; \"\"}", "this("),
    ("{class Outer {def item:String=\"\";class Inner { def item:Int=1; def get=Outer.this.item }}; \"\"}", "item }}"),
    ("{class Read(val a:String){def this()=this(\"abc\")}; new Read().a}", "a}"),
    ("{trait Parent {class Item {def field:String=\"\"}}; class Child extends Parent { class Special extends Item; def fetch=new Special().field };\"\"}", "field }"),
    ("{def use(xs:List[_])=xs.head; \"\":Any}", "head"),
    ("{def use(xs:List[_ <: CharSequence]) = xs.head; \"\":CharSequence}", "head"),
    ("{val hd :: rest = List(\"x\"): @unchecked; hd.trim}", "trim"),
    ("{val x = (List(\"a\"): Seq[String]); x.head.trim}", "trim"),
    ("{def use(value:Any) = value match {case (a,b) => a.toString; case _ => \"\"}; \"\"}", "toString"),
    ("{def use = try \"s\" catch {case _: Throwable => \"x\"}; use.trim}", "trim"),
    ("{def h:PartialFunction[Throwable,Nothing]={case err => throw err}; val t = try \"s\" catch h; t.trim}", "trim"),
    ("{type ~>[A,B] = PartialFunction[A,B]; val show:Throwable ~> String = {case e @ _ => e.getMessage}; \"\"}", "getMessage"),
    ("\"x\" match {case Codes.Parts(first,last) => first; case _ => 0}", "first;"),
    ("\"x\" match {case Codes.Nested.Parts(first,last) => last; case _ => \"\"}", "last;"),
    ("Codes.Parts.sum(List(1,2))", "sum"),
    ("{val parent=new Directory; val c=new parent.Child; c.title}", "title"),
    ("{val parent=new Directory; val c=new parent.Child(); c.title}", "title"),
    ("Long.MaxValue", "MaxValue"),
    ("Int.MinValue", "MinValue"),
    ("Double.NaN", "NaN"),
    ("Float.PositiveInfinity", "PositiveInfinity"),
    ("Boolean.box(true)", "box"),
    ("{import java.lang.Long; Long.MAX_VALUE}", "MAX_VALUE"),
    ("(1L / BigDecimal(2)).setScale(18, BigDecimal.RoundingMode.HALF_EVEN).toLong", "toLong"),
    ("(2 / BigDecimal(3)).setScale(2, BigDecimal.RoundingMode.HALF_UP)", "setScale"),
    ("1L / BigInt(2)", "/"),
    ("{val ctx = new Session(new Catalog); import ctx.catalog.{read, title}; read(1)}", "read(1)"),
    ("{val ctx = new Session(new Catalog); import ctx.catalog._; title.trim}", "trim"),
    ("{val ctx = new Session(new Catalog); import ctx.catalog.{read => fetch}; fetch(1)}", "fetch(1)"),
    ("{val ctx=new Session(new Catalog); import ctx.catalog.Parts; \"s\" match {case Parts(n,label) => n; case _ => 0}}", "n;"),
    ("Option(Map(\"x\" -> \"y\")).getOrElse(Map.empty).get(\"x\").get.trim", "trim"),
    ("Option(Map(1->2)).getOrElse(Map.empty).get(1).get", "get"),
    ("Option(Map(1->2)).getOrElse(Map()).get(1).get", "get"),
    ("Ahead.named(\"x\") match { case Ahead(tag) => tag.trim }", "trim"),
    ("{import demo.domain._; def go(e:world.Event) = e match {case world.Event(tag) => tag.trim}; \"\"}", "trim"),
    ("{class Reader extends FieldTypes {def read(v:PairView):String = v._1.trim}; \"\"}", "trim"),
    ("{def read(v:Shelf#Item):String = v.text.trim; \"\"}", "trim"),
    ("{def read(v:Shelf#Item):String = v.text; \"\"}", "text"),
    ("{val op = Option(InputPlan(\"a\")).getOrElse(OutputPlan(\"b\")); op.serial.trim}", "trim"),
    ("{val op = Option(InputPlan(\"a\")).getOrElse(OutputPlan(\"b\")); op.serial}", "serial"),
    ("Map(\"a\" -> \"b\").map { case (k,v) => v.trim }.mkString(\",\").trim", "trim"),
    ("Map(\"a\" -> \"b\").map(_._1).head.trim", "trim"),
    ("Map(\"a\" -> 1).map{case (k,v) => (v,k)}.head._2.trim", "trim"),
    ("Map(\"a\" -> 1).flatMap{case (k,v) => List(k,k)}.head.trim", "trim"),
    ("List((1, \"x\")).toMap.map(_._2.trim).head.trim", "trim"),
    ("{val byId=Map(1 -> \"x\",2 -> \"y\"); byId.map(_._2).mkString(\"-\")}", "mkString"),
    ("{val x=List(1,2); val r=x.length until (x.length+1); r.head}", "head"),
    ("{import demo.`type`.Path; val p = new Path(); p.label.trim}", "trim"),
    ("{class Mixed extends Root with Middle with Last { def show:String = super.value.trim }; \"\"}", "trim"),
    ("{val r = new MarkerChild; new ViaParent().read(r).trim}", "trim"),
    ("new ViaParent().read(new MarkerChild)", "read"),
    ("{def use(e:EmitPairs) = e.emit(1,\"a\").head._1.trim; \"\"}", "trim"),
    ("{def use(e:EmitMixed[Int]) = e.emit(\"a\",3).get._1.trim; \"\"}", "trim"),
    ("{def use(e:EmitMixed[String]) = e.emit(3,\"a\").get._2.trim; \"\"}", "trim"),
    ("(Map(\"a\" -> 1) ++ Map(\"b\" -> 2)).get(\"a\").get", "get"),
    ("(Map(\"a\" -> \"w\") ++ Map(\"b\" -> \"hi\")).get(\"a\").get.trim", "trim"),
    ("Map(\"a\" -> 1).filterKeys(_.nonEmpty).map{case (k,v) => (k,v)}.toMap.get(\"a\").get", "get"),
    ("Map(\"a\" -> 1).filterKeys(_.nonEmpty).map(_._1).head.trim", "trim"),
    ("{ class Log extends LogParent { def use = stamp\"ok\" }; \"\" }", "stamp\""),
    ("{ import TextMode._; \"abc\".decorate }", "decorate"),
    ("{ import TextMode._; TextMode.prove(1) }", "prove"),
    ("{ import TextMode._; (\"key\", 1).label }", "label"),
    ("LazyText.write(new DecoratedText)", "write"),
    ("r.data.sum", "sum"),
    ("Array(1.0,2.0).sum", "sum"),
    ("Array(\"a\").max", "max"),
    ("(\"a\" +: Array(\"b\")).head.trim", "trim"),
    ("(Array(\"b\") :+ \"c\").last.trim", "trim"),
    ("Adapt.takeShort(0)", "takeShort"),
    ("Adapt.takeShort(-32768)", "takeShort"),
    ("Adapt.takeChar(65)", "takeChar"),
    ("Adapt.takePair(1,\"a\")", "takePair"),
    ("Some(1,\"a\").get._2.trim", "trim"),
    ("{ val ops:Array[Int=>String] = Array(_.toString); ops(0)(1).trim }", "trim"),
    ("r.data.zipWithIndex.head._2", "_2"),
    ("Array.ofDim[String](2,3).head.head.trim", "trim"),
    ("{ val xs=Array.ofDim[String](3,2); xs(0)(1).trim }", "trim"),
    ("{ val xs=Array(Array(\"\"),Array(\"a\")); xs(1)(0).trim }", "trim"),
    ("Array(\"a\", \"b\").zipWithIndex.map{case (s,i) => s.charAt(i)}.head", "head"),
    ("{ class Log extends LogParent { def use = stamp\"\"\"hello $r\"\"\" + stamp\"there\" }; \"\" }", "stamp\"there\""),
    ("r.say(1).isInstanceOf[Int] && r.asInstanceOf[Tasks].say(1) == 1", "&&"),
    ("r.say(1) < r.asInstanceOf[Tasks].say(2) && r.asInstanceOf[Tasks].say(2) <= r.say(3)", "&&"),
    ("{ val xs=r.ints; val ys=xs; val value=(xs,ys); value._1.head }", "head"),
    ("{ def check:Option[String=>Boolean] = Some(_.isEmpty); false }", "isEmpty"),
    ("{ def check:Option[String=>Int] = 1 match { case 1=>Some(_.length); case _=>None }; 1 }", "length"),
    ("{ val f:Option[String=>String] = Some(s => s.trim); \"\" }", "trim"),
    ("{ class Reader(data:String){ def get(data:Int)=this.data.trim }; \"\" }", "trim"),
    ("{ import Converters._; def detail(xs:Envelope[_])=xs.detail; \"\" }", "detail"),
    ("java.util.Arrays.copyOf(r.data,2).head", "head"),
    ("java.util.Arrays.copyOfRange(r.data,0,1).head", "head"),
    ("java.util.Arrays.copyOf(r.boxedData,2).head", "head"),
    ("{val is = List(1,2); val i2 = is.toArray; i2.head}", "head"),
    ("Stages.named.toString.trim", "trim"),
    ("Stages.custom(7).toString.trim", "trim"),
    ("Stages.sizeOf(r.data)", "sizeOf"),
    ("new Appended(List(new Narrow),new Broad).last", "last"),
    ("Widen.prepend(new Narrow,List(new Broad)).head", "head"),
    ("new Lifted[String]().add(List(\"n\"),\"ok\").last.trim", "trim"),
    ("Over.lookup(Map(\"a\" -> 1))", "lookup"),
    ("Over.lookup(new java.util.HashMap[String,String](), \"x\")", "lookup"),
    ("Over.read(\"a\")", "read"),
    ("Over.read(1,2).trim", "trim"),
    ("{def check(fn:Redirect.RenderNumber)=fn(1).trim; \"\"}", "trim"),
    ("Redirect.many(Array(\"a\"))", "many"),
    ("new AllValues(Array(\"x\")).data.length", "length"),
    ("{class Run extends Runner[String] {def single = Tick(\"ok\").label.trim}; \"\"}", "trim"),
    ("{class Run extends Runner[String] {def all = Steps(\"name\",\"ok\",\"done\").items.head.trim}; \"\"}", "trim"),
    ("{val r2 = new StringRunner; r2.Tick(\"yes\").label.trim}", "trim"),
    ("{val r2 = new StringRunner; r2.Steps(\"x\",\"y\",\"z\").items.head.trim}", "trim"),
    ("java.util.Arrays.asList(List(\"ok\",\"x\"):_*).get(0).trim", "trim"),
    ("new java.lang.ProcessBuilder(List(\"a\"):_*).command().get(0).trim", "trim"),
    ("{val p:java.nio.file.Path=null; val opts=List.empty[java.nio.file.CopyOption]; java.nio.file.Files.copy(p,p,opts:_*)}", "copy"),
    ("{val m:java.util.Map[String,String]=null; Option(m).getOrElse(new java.util.HashMap).get(\"x\").trim}", "trim"),
    ("{val m:java.util.Map[String,String]=null; Option(m).getOrElse(new java.util.HashMap()).get(\"x\").trim}", "trim"),
    ("List(\"1\").map { java.lang.Integer.parseInt }.head", "head"),
    ("List(\"abc\").map { r.say }.head.trim", "trim"),
    ("List(1).map { identity }.head", "head"),
    ("{val m:scala.collection.mutable.LinkedHashMap[Int,String] = new scala.collection.mutable.LinkedHashMap ++= List((1,\"a\")); m(1).trim}", "trim"),
    ("r.ints.reduce((a,b) => a + b)", "reduce"),
    ("r.ints.reduceOption(_ + _).get", "get"),
    ("r.ints.reduceLeftOption((a,b) => a - b).get", "get"),
    ("List(\"x\").reduce((l,r)=> if(l.isEmpty) r else l).trim", "reduce"),
    ("List(\"x\").reduceLeft((a,b) => a.trim + b.trim)", "reduceLeft"),
    ("List(\"x\").reduceRight((a,b)=>a.trim + b.trim)", "reduceRight"),
    ("List(new Predicate).reduce(_ && _).sql", "sql"),
    ("List(new Predicate).reduceOption(_ || _).get.sql", "sql"),
    ("(new Predicate < 3).sql", "sql"),
    ("(new Predicate >= 3).sql", "sql"),
    ("{import demo.conditions.expressions._; List(new Predicate).reduce(_ and _).sql}", "sql"),
    ("{import demo.conditions.expressions._; (new Predicate <> 1).sql}", "sql"),
    ("r.ints.reduce((a:Any,b:Any)=>b.toString)", "reduce"),
    ("r.ints.reduce[Any]((x,y)=>true)", "reduce"),
    ("{import Builders._; Feature(2)}", "Feature"),
    ("{import Builders._; Feature(\"hello\")}", "Feature"),
    ("{import Builders._; Feature.apply(3)}", "apply"),
    ("{import Builders._; Feature.parse(3)}", "parse"),
    ("{import Builders._; Hint(1)}", "Hint"),
    ("{def check(x:Stages.Value)=x.id;check(Stages.named)}", "check"),
    ("{import Stages._; def check(x:Value)=x.id;check(named)}", "check"),
    ("{def select(x:Stages.Value):Int=x.id;select(Stages.custom(7))}", "id"),
    ("{def num(x:Option[BigInt]):Long=0L; num(Some(1L))}", "num"),
    ("{def num(x:Option[BigInt]):Long=0L; num(Some(1))}", "num"),
    ("{def num(x:BigInt):Long=0L; num(1L)}", "num"),
    ("{def num(x:(BigInt,Long)):Long=0L; num((1,1))}", "num"),
    ("{def num(x:List[BigInt]):Long=0L; num(List(1))}", "num"),
    ("{val f = if (true) Sized(1) else Auto; f.aspect}", "aspect"),
    ("{val f = if (true) Auto else Sized(2); f.aspect}", "aspect"),
    ("{def frame(v:Frame)=v.aspect; frame(if(true) Sized(3) else Auto)}", "frame"),
]
BAD = [
    "{def num(x:Option[BigInt]):Long=0L; val x=Some(1);num(x)}",
    "{def check(x:Stages.Value)=x.id;check(7)}",
    "{def frame(v:Frame)=v.aspect; frame(if(true) Sized(3) else \"no\")}",
    
    "{import Builders._; Feature(true)}",
    "{import Builders._; Hint(true)}",
    "{import Builders._; new Feature(1)}",
    
    "r.ints.reduce((a:String,b:String)=>b.trim)",
    "r.ints.reduce[Int]((x,y)=>true)",
    "{import demo.conditions.expressions._; (new Predicate <> \"s\").sql}",
    
    "r.ints.reduce((x,y) => y.toString)",
    "r.ints.reduceOption((x,y) => true)",
    "List(\"x\").reduceLeft((x,y)=>1)",
    "new Predicate && 1",
    "new Predicate >= \"no\"",
    
    
    "new java.lang.ProcessBuilder(r.ints:_*)",
    "java.nio.file.Files.copy(null.asInstanceOf[java.nio.file.Path], null.asInstanceOf[java.nio.file.Path], List(\"bad\"):_*)",
    
    "{class Check extends Runner[String] { def check = Tick(1) }}",
    "{class Check extends Runner[String] { def check = Steps(\"name\",\"ok\",1) }}",
    "{val r2 = new StringRunner; r2.Tick(\"yes\", false)}",
    
    "{val words=Array(\"x\"); Redirect.many(words)}",
    "Redirect.many(Array[String](\"x\"))",
    
    "Over.lookup(new java.util.HashMap[String,Int]())",
    "Over.read(1)",
    "{val xs=new Cell(new Narrow); Widen.strict(xs,new Broad)}",
    "Widen.exact[Long](r.ints)",
    "java.util.Arrays.copyOf(r.data,2,null)",
    "Stages.sizeOf(\"hello\")",
    "r.say(1)==1 && r.asInstanceOf[Tasks].say(1)",
    "Adapt.takeShort(65536)",
    "Adapt.takeChar(Adapt.takeShort(1))",
    "Adapt.takeShort(32768)",
    "Adapt.takeShort(-32769)",
    "Adapt.takeShort(r.sum(1,2))",
    "Adapt.takeChar(-1)",
    "Adapt.takeChar(65536)",
    "Adapt.takePair(\"a\",1)",
    "{ class Unrelated { def use = stamp\"ok\" }; \"\" }",
    "{ TextMode.prove(1) }",
    "{val x,y=\"v\"; y.substring(\"wrong\")}",
    "{val pair = \"(.*),(.*)\".r; \"a,b\" match {case pair(first,last)=>last.substring(false)}}",
    "Helper.render(\"hi\")",
    "Services.echo(123)",
    "new Proc().both[Int]{(x:String,y:Int)=>y}",
    "new Proc().run[Int,String]((x:Int)=>x+1)",
    "new Proc().run((x:Int,y:Int)=>x+y)",
    "new Proc().pair((x:Int,y:Int)=>x+y)",
    "{def step(f:Int=>Iterator[(Long,String)]):Long=1L; step{i=>val xs=Iterator((i,\"a\"));xs}}",
    "{def num(x:Option[Long]):Long=0L; val n=Some(1); num(n)}",
    "{def num(x:(Long,Long)):Long=x._2; val n=(1L,1); num(n)}",
    "new Codec().convert(\"oops\")",
    "{implicit val x:Convert[Int,Int]=null; implicit val y:Convert[Int,String]=null;new Codec().convert(1)}",
    "new Codec().expectLongs(r.ints)",
    "new Codec().boxedList(r.ints)",
    "{def wrong[T <: TwinKey[Int]](x:T) = new Pairing().first(x); 1}",
    "{def wrong[T <: Width](x:T) = new Pairing().first(x); 1}",
    "new Pairing().other(new Width {def width=1})",
    "new Pairing().other(new TwinKey[String] {def key=\"foo\"})",
    "new Pairing().only(\"abc\")",
    "{val fn:(Tasks,Int)=>Int = r.ints.size match {case 1 => (t,n) => t.sum(n,\"a\"); case _ => (t,n) => 0};fn(r,0)}",
    "(new UserKeys).number(\"no\")",
    "(new UserKeys).seq(List(1))",
    "(new UserKeys).level(\"x\")",
    "{import demo.Keys.Key; val x:Key=3; r.concat(x)}",
    "{import demo.Keys.Labels; val x:Labels=Map.empty; x(4)}",
    "(new UserKeys).labels(Map(1->\"yes\"))",
    "{val m=Map.empty; (new Params).opts(m)}",
    "(new Params).opts(Map.empty[Int,String])",
    "(new Params).values(Array.empty[Int])",
    "{val m=Set.empty; (new Params).keys(m)}",
    "(new Params).opts(Map.empty[Nothing,Nothing])",
    "(new Params).values(Array.empty[Nothing])",
    "{val h=new Hooks; h.listen(h.run())}",
    "{val h=new Hooks; h.listen(h.suffix(\"x\")())}",
    "{val h=new Hooks; h.listen(h.getter)}",
    "{val h=new Hooks; h.read(h.count())}",
    "{val h=new Hooks; h.take(new Array[Short](3))}",
    "(new Coercion).accept(1)",
    "(new Coercion).zero(println(\"x\"))",
    "(new Coercion).ints(new Array[Short](2))",
    "(new Coercion).effect((i: Int) => println(i))",
    "(new Coercion).big(false)",
    "{val f=(s:String)=>s.trim; f(123)}",
    "{val fn=math.sin _; fn(\"hi\")}",
    "{val x= f(1); def f(n:Int):Int=n+1; x.toString}",
    "{def f(n:Int):Int=n; f(\"x\")}",
    "{def f(n:String):Int=n.length; f(2)}",
    "new Boundaries().count(1)",
    "r say (if (r.ints.isEmpty) false else true)",
    "r say { true }",
    "(for (f<-r.ints) yield f.toString).head.substring(false)",
    "r say (r.ints match { case Nil=>true;case _=>false })",
    "{import scala.collection.JavaConverters._; val j:java.util.List[String]=null; j.asScala.apply(\"x\")}",
    "{import scala.collection.JavaConverters._; List(\"hi\").asJava.get(\"x\")}",
    "new Score(0) ++ false",
    "1 +: new Score(2)",
    "\"z\" :: new Score(2)",
    "new Score(2) label (3, \"hi\")",
    "new Score(2) each 1",
    "r say true",
    "r sum (1, \"b\")",
    "require(\"text\")",
    "r.data.apply(\"text\")",
    "List(1).flatMap(x=>x+1)",
    "List(1).flatten",
    "List(false).map(_.toString).flatMap(_=>5)",
    "List[Int](1, 3L)",
    "List[String](\"ok\",2)",
    "List[Int](null,2)",
    "List(2).map(x=>Some(x+1)).flatten.map(r.concat(_))",
    "List(1).map((s:String)=> s.length)",
    "(new Defaults).use(r.split(_, false), r.say(_))",
    "(new Defaults).touch()(1)",
    "r.combine(r.say(_))",
    "List(true).map(r.say(_))",
    "r.answer(r.sum(_))",
    "List(1).map(r.split(_, false))",
    "List(1).map((_: String).length)",
    "(new Context).first(Box(\"a\"))",
    "(new Context).first[String](77)",
    "(new Context).name(\"missing\")",
    "(new Context).together(\"no key\",\"ok\")",
    "Box(\"x\", 1) match {case Box(name) => name}",
    "Box(\"t\", 1) match {case Box(a,b,c)=>b}",
    "\"abc\" match {case Email(a,b,c)=>a;case _=>\"\"}",
    "\"abc\" match {case Visible(v)=>1;case _=>0}",
    "Box(\"x\", 1) match {case Box(name,id) => r.sum(name)}",
    "(new Patterns).maybe match {case Some(Box(a,b)) => r.concat(b);case _=>\"\"}",
    'r.sum("text")','r.both("x") { 9 }','r.later(2)','r.choose()(missing="y")',
       'r.split(value=true, by=3)', 'r.say(false)', 'r.concat()', '{ import Support._; "x".again(false) }', 'r.combine(x => x)', 'r.answer((s, n) => n)']
USE = "package demo\nclass Test {\n"
JAVA = """package demo;
public class Use {
  String evidence(Context context, String input, scala.math.Ordering<String> ord, Key<String> key) {
    String suffix = context.together(input, "ok", ord, key);
    return context.first(input, ord) + context.fallback(suffix, key, ord);
  }
  void callbacks(Hooks h) {
    scala.Function1<scala.Function0<String>, String> log = h.log();
    Byte head = h.<Byte>echo(new byte[5]);
    String key = h.listen(() -> scala.runtime.BoxedUnit.UNIT);
  }
  void check(Tasks t) {
    Fields fields = new Fields();
    String title = fields.title();
    int size = fields.n() + fields.size();
    String caption = fields.caption();
    java.util.List<String> local = new LocalTypes().javaItems();
    scala.collection.immutable.List<String> other = new Defaults().items();
    scala.collection.immutable.List<Object> values = t.ints();
    scala.collection.immutable.List<Integer> boxed = t.boxed();
    Wrapped<String> named = new Wrapped<>("one", 1);
    Wrapped<String> primary = new Wrapped<>("two");
    int[] numbers = t.data();
    Integer[] others = t.boxedData();
  }
  public String test(Tasks tasks) {
    return tasks.later(() -> "ok") + tasks.sum(scala.collection.immutable.List$.MODULE$.empty());
  }
}
"""


# Scala 3 can unpack a tuple parameter when the argument is a lambda.
UNTUPLED = [
    ("new Proc().build((x:Int,y:Int,z:Int)=>3)", "build"),
    ("new Proc().pair((s,n)=>s.trim)", "pair"),
    ("new Proc().pair((s:String,n:Int)=>s.length + n)", "pair"),
    ("new Patterns().pairs.map((s,n) => s.trim).head", "head"),
]


TYPED_LAMBDA = ("{ def f:String=>String = { x: String => { val y = x.trim; y } }; \"\" }", "trim")


def check(version, build):
    cases = CASES if version.startswith("2.12") else [
        (expr.replace("scala.collection.JavaConverters", "scala.jdk.CollectionConverters"), name)
        for expr, name in CASES
    ]
    scala3 = version.startswith("3.")
    view = "scala.Conversion[A, List[String]]" if scala3 else "A => List[String]"
    cases = cases + (UNTUPLED if scala3 else []) + [
        ('{def use[A](x:A)(implicit ev: ' + view + ') = x.head.trim; ""}', "trim"),
    ]
    if not version.startswith("2.12"):
        cases += [(f'r.ints.iterator.to({factory}).head', 'head') for factory in ["List", "Seq", "Vector", "Set", "Iterable"]]
    if not scala3:
        cases.append(("(new demo.selectors.ContextValue(4)).selected", "selected"))
        cases.append(TYPED_LAMBDA)
    failures = BAD + ([TYPED_LAMBDA[0]] if scala3 else [e for e, _ in UNTUPLED])
    label = "scala-" + version
    folder = ROOT / label / "calls"
    output = folder / "classes"
    output.mkdir(exist_ok=True, parents=True)
    lib = folder / "Tasks.scala"
    calls = folder / "Test.scala"
    jar = folder / "tasks.jar"
    src = USE + "".join(f"  def probe{i}(r: Tasks) = {expr}\n" for i,(expr,_) in enumerate(cases)) + "}\n"
    bad = USE + "".join(f"  def wrong{i}(r: Tasks) = {expr}\n" for i,expr in enumerate(failures)) + "}\n"
    java = folder / "Use.java"
    java_src = JAVA.replace("scala.Function0<String>", "String") if version.startswith("3.") else JAVA
    cp = get_cp(label)
    if build:
        lib.write_text(API)
        calls.write_text(src)
        java.write_text(java_src)
        compile_source("scala", version, output, [lib, calls])
        with zipfile.ZipFile(jar,"w") as archive:
            for path in output.rglob("*"):
                if path.is_file() and not path.name.startswith("Test"):
                    archive.write(path,path.relative_to(output))
        sp.run(["javac","-proc:none","-cp",os.pathsep.join([str(output),cp]),"-d",output,java],check=True)
        invalid = folder / "Bad.scala"
        invalid.write_text(bad)
        main = "dotty.tools.dotc.Main" if version.startswith("3.") else "scala.tools.nsc.Main"
        cmd = ["java", "-cp", cp, main, "-classpath", os.pathsep.join([str(output), cp]),
               "-d", output, invalid]
        def errors():
            res = sp.run(cmd, capture_output=True, text=True)
            return res.stderr + res.stdout
        log = errors()
        # Scala 3 can stop before pattern exhaustivity if another probe
        # fails during typing. Retry only the missing sites in isolation.
        reported = set(map(int, re.findall(r'Bad.scala:(\d+):', log)))
        for i, line in enumerate(bad.splitlines()[2:-1], 3):
            if i not in reported:
                invalid.write_text(USE + "\n" * (i-3) + line + "\n}\n")
                log += errors()
        invalid.write_text(bad)
        (folder/"errors").write_text(log)
    assert lib.read_text() == API and calls.read_text() == src and java.read_text()==java_src
    lines = set(map(int,re.findall(r'Bad.scala:(\d+):',(folder/"errors").read_text())))
    assert lines == set(range(3,len(failures)+3)), (version,lines)
    info = sp.check_output(["javap", "-classpath",output,"-public","demo.Test"],text=True)
    expected = {int(i): ty for ty,i in re.findall(r"public (\S+) probe(\d+)\(",info)}
    assert len(expected) == len(cases),info
    fail = 0
    for mode in ["live","binary"]:
        classpath = [p for p in cp.split(os.pathsep) if Path(p).name.startswith(("scala-library-","scala3-library_3-"))]
        if mode=="binary":
            classpath.append(str(jar))
        with Lsp(options={"classpath":classpath, "scalaVersion":version}) as lsp:
            lsp.ready()
            uri = "file:///test/demo/Test.scala"
            caller = "file:///test/demo/Use.java"
            if mode=="live":
                api = "file:///test/demo/Tasks.scala"
                lsp.open(api,API)
            lsp.open(uri,src)
            lsp.open(caller,java_src)
            for doc in ([uri, caller, api] if mode=="live" else [uri,caller]):
                issues = lsp.diagnostics(doc)
                if issues:
                    print(version,mode,doc,[(d['range']['start']['line']+1,d["message"]) for d in issues])
                    fail += 1
            for i,(expr,name) in enumerate(cases):
                value = lsp.call("javaLsp/resolve",at(uri,src,src.index(expr, src.index(f"probe{i}("))+expr.rindex(name))) or {}
                # A nested class uses dots in a source path and $ in a JVM name.
                want = expected[i]
                if mode == "live" and "$" in want and (output / (want.replace(".", "/")+".class")).exists():
                    want = want.replace("$",".")
                if value.get("result") != want or not value.get("precise") or not value.get("location"):
                    print(version,mode,expr,"expected",expected[i],"got",value)
                    fail += 1
            # Pre-imported values and inherited trait methods keep their
            # Scala declarations even in the presence of JVM forwarders.
            for text, word, owner in [
                ("List(List(1), Nil)", "Nil", "scala.package"),
                ("Map.empty)", "Map", "scala.Predef"),
                ("r.ints.size", "size", "scala.collection.SeqLike" if version.startswith("2.12") else "scala.collection.SeqOps"),
            ]:
                value = lsp.call("javaLsp/resolve", at(uri, src, src.index(text) + text.index(word)))
                assert value["owner"] == owner and value["location"], (version, mode, text, value)
            # Check the invariant key before JVM erasure as well as the
            # compiler-observed Int returned by reading each fallback map.
            for empty in ["Map.empty", "Map()"]:
                expr = f"Option(Map(1->2)).getOrElse({empty})"
                site = src.index(expr) + expr.index("getOrElse")
                value = lsp.call("javaLsp/resolve", at(uri,src,site))
                assert value["result"] == "scala.collection.immutable.Map<scala.Int, scala.Int>", (version, mode, value)
            # A qualified alias and both ends of a renamed import must
            # navigate to the same declaration in source or in a JAR.
            names = ["Keys.Names[String]", "Keys.Labels;", "Labels=>Table", "labels:Table="]
            sites = [src.index(word) + word.index(label) for word,label in zip(names, ["Names","Labels","Labels","Table"])]
            answers = [lsp.call("javaLsp/resolve", at(uri,src,i)) or {} for i in sites]
            assert all(a.get("precise") and a.get("location") for a in answers), (version,mode,answers)
            assert answers[0]["result"] == "scala.collection.immutable.List<java.lang.String>", answers
            assert answers[1]["location"] == answers[2]["location"] == answers[3]["location"], answers
            # Keep each document below the diagnostic budget. Preserve
            # original line numbers for comparison with the compiler.
            observed = set()
            for batch, start in enumerate(range(0, len(failures), 40), 2):
                block = bad.splitlines(keepends=True)[2+start:2+min(start+40,len(failures))]
                lsp.change(uri,USE + "\n"*start + "".join(block) + "}\n",batch)
                observed.update(d["range"]["start"]["line"]+1 for d in lsp.diagnostics(uri))
            if lines != observed:
                print(version,mode,"missing",lines-observed,"unexpected",observed-lines)
                fail += 1
    print(version,len(cases)*2,"bindings",len(failures)*2,"diagnostics",fail,"differences",flush=True)
    return fail


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--versions",nargs="*",default=SCALA)
    cli.add_argument("--build",action="store_true")
    options = cli.parse_args()
    raise SystemExit(bool(sum(check(v,options.build) for v in options.versions)))
