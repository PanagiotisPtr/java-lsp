// Test-only K2 probe. Emit the selected declarations and substituted types
// before JVM lowering, with offsets in the original UTF-16 source.
@file:OptIn(org.jetbrains.kotlin.compiler.plugin.ExperimentalCompilerApi::class,
    org.jetbrains.kotlin.name.ClassIdBasedLocality::class)
package oracle

import org.jetbrains.kotlin.compiler.plugin.CompilerPluginRegistrar
import org.jetbrains.kotlin.config.CompilerConfiguration
import org.jetbrains.kotlin.diagnostics.DiagnosticReporter
import org.jetbrains.kotlin.fir.FirSession
import org.jetbrains.kotlin.fir.analysis.checkers.MppCheckerKind
import org.jetbrains.kotlin.fir.analysis.checkers.context.CheckerContext
import org.jetbrains.kotlin.fir.analysis.checkers.expression.ExpressionCheckers
import org.jetbrains.kotlin.fir.analysis.checkers.expression.FirExpressionChecker
import org.jetbrains.kotlin.fir.analysis.extensions.FirAdditionalCheckersExtension
import org.jetbrains.kotlin.fir.analysis.getChild
import org.jetbrains.kotlin.fir.expressions.*
import org.jetbrains.kotlin.fir.extensions.FirExtensionRegistrar
import org.jetbrains.kotlin.fir.extensions.FirExtensionRegistrarAdapter
import org.jetbrains.kotlin.fir.references.FirResolvedNamedReference
import org.jetbrains.kotlin.fir.resolve.fullyExpandedType
import org.jetbrains.kotlin.fir.resolve.providers.firProvider
import org.jetbrains.kotlin.fir.symbols.impl.*
import org.jetbrains.kotlin.fir.types.*
import org.jetbrains.kotlin.lexer.KtTokens
import org.jetbrains.kotlin.text

class KotlinBindings : CompilerPluginRegistrar() {
    override val supportsK2 = true
    override val pluginId = "oracle"
    override fun ExtensionStorage.registerExtensions(configuration: CompilerConfiguration) {
        FirExtensionRegistrarAdapter.registerExtension(Extensions())
    }
}

private class Extensions : FirExtensionRegistrar() {
    override fun ExtensionRegistrarContext.configurePlugin() {
        +::Checks
    }
}

private class Checks(session: FirSession) : FirAdditionalCheckersExtension(session) {
    override val expressionCheckers = object : ExpressionCheckers() {
        override val qualifiedAccessExpressionCheckers = setOf(Emit)
    }
}

private fun render(t: ConeKotlinType, depth: Int = 0): String {
    if (depth > 14) return "?"
    var ty = t.lowerBoundIfFlexible()
    // A captured star's bound may itself be a captured variable, as
    // with an E : B, B : Element chain. Follow only the outer read.
    var nullable = ty.isMarkedNullable
    var steps = 0
    while (depth == 0 && ty is ConeCapturedType && steps++ < 12) {
        val bound = ty.constructor.projection.type ?: ty.constructor.supertypes?.firstOrNull() ?: break
        ty = bound.lowerBoundIfFlexible()
        nullable = nullable || ty.isMarkedNullable
    }
    val name = when (ty) {
        is ConeCapturedType -> {
            // The type of a read through a star is bounded by the type
            // parameter. Keep stars inside an unconsumed projection.
            val inferred = ty.constructor.projection.type
            val projected = inferred?.let { render(it, depth + 1) } ?: "*"
            return if (nullable && !projected.endsWith("?")) "$projected?" else projected
        }
        is ConeIntersectionType -> return ty.intersectedTypes.joinToString(" & ") { render(it, depth + 1) }
        is ConeTypeParameterType -> ty.lookupTag.name.asString()
        is ConeDefinitelyNotNullType -> return render(ty.original, depth + 1).removeSuffix("?")
        else -> ty.classId?.asSingleFqName()?.asString() ?: return "?"
    }
    val params = if (ty.typeArguments.isEmpty()) "" else
        ty.typeArguments.joinToString(",", "<", ">") { it.type?.let { t -> render(t, depth + 1) } ?: "*" }
    return name + params + (if (nullable) "?" else "")
}

private object Emit : FirExpressionChecker<FirQualifiedAccessExpression>(MppCheckerKind.Common) {
    context(context: CheckerContext, reporter: DiagnosticReporter)
    override fun check(expression: FirQualifiedAccessExpression) {
        val ref = expression.calleeReference as? FirResolvedNamedReference ?: return
        val symbol = ref.resolvedSymbol as? FirCallableSymbol<*> ?: return
        val source = ref.source ?: return
        val file = context.containingFile?.path ?: return
        val id = symbol.callableId
        val tag = when {
            symbol is FirConstructorSymbol -> "constructor"
            symbol is FirValueParameterSymbol || id?.isLocal != false -> "local"
            expression is FirFunctionCall -> "call"
            else -> "selection"
        }
        val word = if (tag == "constructor") id?.classId?.shortClassName?.asString() ?: return else symbol.name.asString()
        if (word != source.text.toString()) return
        val owner = id?.classId?.asSingleFqName() ?: id?.packageName ?: "-"
        val provider = context.session.firProvider
        val primary = symbol is FirConstructorSymbol && symbol.isPrimary
        val header = if (primary) id?.classId?.let { provider.getFirClassifierByFqName(it)?.source } else symbol.source
        val declaration = header?.getChild(KtTokens.IDENTIFIER, depth = 1)
        val target = when {
            declaration?.text?.toString() != word -> null
            tag == "local" -> file
            primary -> id?.classId?.let { provider.getFirClassifierContainerFileIfAny(it)?.sourceFile?.path }
            else -> provider.getFirCallableContainerFile(symbol)?.sourceFile?.path
        }
        val dest = if (target != null) "$target:${declaration!!.startOffset}" else "-"
        var value: FirExpression = expression
        for (outer in context.containingElements.asReversed()) {
            when {
                outer is FirImplicitInvokeCall && outer.dispatchReceiver === value -> value = outer
                outer is FirSmartCastExpression && outer.originalExpression === value -> value = outer
                outer is FirSafeCallExpression && outer.selector === value -> value = outer
            }
        }
        val raw = render(value.resolvedType)
        val expanded = render(value.resolvedType.fullyExpandedType())
        println(listOf(file, tag, source.startOffset, owner, word, raw, dest, expanded).joinToString("\t"))
    }
}
