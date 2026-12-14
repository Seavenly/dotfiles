package android.view

class KeyEvent(
    val action: Int,
    val keyCode: Int,
    val metaState: Int,
    val repeatCount: Int,
) {
    fun hasModifiers(modifiers: Int) = metaState == modifiers
    fun hasNoModifiers() = metaState == 0
}
