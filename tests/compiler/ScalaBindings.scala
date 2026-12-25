// Test-only differential oracle. Stop before Scala erases applied types.
import scala.tools.nsc.{Global, Settings}
import scala.tools.nsc.reporters.StoreReporter
import scala.io.Source

object ScalaBindings {
  def main(args: Array[String]): Unit = {
    val settings = new Settings
    settings.classpath.value = args(0)
    settings.Yrangepos.value = true
    settings.stopAfter.value = List("typer")
    val reporter = new StoreReporter(settings)
    val g = new Global(settings, reporter)
    val run = new g.Run
    val in = Source.fromFile(args(1), "UTF-8")
    try run.compile(in.getLines().toList) finally in.close()
    if (reporter.hasErrors) {
      reporter.infos.filter(_.severity == reporter.ERROR).take(30).foreach(println)
      sys.error("Cannot establish a reference for these sources")
    }
    import g._

    def render(t: Type, structural: Boolean, depth: Int = 0): String = {
      if (t == null || depth > 12 || t == NoType || t.isErroneous) return "?"
      val ty = t.finalResultType.widen.dealias
      val s = ty.typeSymbol
      if (structural) ty match {
        // Keep the structure behind compiler-internal refinement symbols
        // and existential skolems. Never turn a named type parameter into _.
        case RefinedType(parents, decls) if decls.isEmpty && parents.nonEmpty =>
          return parents.map(p => render(p, true, depth+1)).mkString(" & ")
        case _ if s.isExistentiallyBound || s.isExistentialSkolem =>
          val TypeBounds(lo, hi) = s.info.bounds
          val upper = render(hi, true, depth+1)
          val lower = render(lo, true, depth+1)
          return if (depth == 0) upper
            else if (lower != "scala.Nothing") "? super " + lower
            else if (upper != "scala.Any") "? extends " + upper
            else "?"
        case _ =>
      }
      val name = if (s.isTypeParameterOrSkolem) s.name.decodedName.toString
        else if (structural) scala.reflect.NameTransformer.decode(s.fullName) else s.fullName
      if (ty.typeArgs.isEmpty) name
      else ty.typeArgs.map(a => render(a,structural,depth+1)).mkString(name+"<",",",">")
    }
    run.units.foreach { unit =>
      val source = new String(unit.source.content)
      println("file\t" + unit.source.path)
      val seen = scala.collection.mutable.Set.empty[Int]
      object visit extends Traverser {
        override def traverse(tree: Tree): Unit = {
          def target(t:Tree):Tree = t match {
            case Apply(f,_) => target(f)
            case TypeApply(f,_) => target(f)
            case _ => t
          }
          val ref = target(tree)
          val sym = ref.symbol
          val local = ref.isInstanceOf[Ident] && sym != null && sym.isTerm && !sym.isMethod &&
              !sym.isModule && sym.owner.isMethod && sym.pos.isDefined
          if ((ref.isInstanceOf[Select] || ref.isInstanceOf[Ident]) &&
              sym != null && (local || sym.isMethod) && !sym.isConstructor &&
              ref.pos.isRange && !ref.pos.isTransparent && !sym.isSynthetic) {
            val word = sym.name.decodedName.toString
            val i = ref.pos.point
            // Compiler-generated applications and implicit arguments can
            // share the position of an unrelated expression.
            if (word.matches("[a-zA-Z_$][a-zA-Z0-9_$]*") && source.startsWith(word,i) &&
                (i+word.length == source.length || !Character.isJavaIdentifierPart(source(i+word.length))) &&
                !seen(i)) {
              seen += i
              val p = sym.pos
              val dest = if (p.isDefined) p.source.path + ":" + p.point else "-"
              val kind = if (local) "local" else if (sym.isAccessor) "accessor" else if (tree.isInstanceOf[Apply]) "call" else "selection"
              println(List(kind, i, sym.owner.fullName, word, render(tree.tpe, false), dest,
                render(tree.tpe, true)).mkString("\t"))
            }
          }
          super.traverse(tree)
        }
      }
      visit.traverse(unit.body)
    }
  }
}
