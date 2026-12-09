package android.widget

class FrameLayout {
    class LayoutParams(width: Int, height: Int) : android.view.ViewGroup.LayoutParams(width, height) {
        @JvmField var leftMargin = 0
        @JvmField var topMargin = 0
    }
}
