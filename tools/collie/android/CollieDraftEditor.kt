package dev.collie.prototype

import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.text.InputType
import android.view.Gravity
import android.view.ViewGroup
import android.view.Window
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject
import android.text.Editable
import android.text.TextWatcher

internal class CollieDraftEditor(
    private val activity: Activity,
    private val emit: (String) -> Unit,
) {
    private var dialog: Dialog? = null

    fun close() {
        dialog?.dismiss()
    }

    fun dispatch(raw: String) {
        val request = JSONObject(raw)
        if (request.optString("op") == "close") {
            close()
            return
        }
        val token = request.getLong("token")
        close()
        val window = Dialog(activity)
        window.requestWindowFeature(Window.FEATURE_NO_TITLE)
        dialog = window
        var submitted = false
        var ready = false
        var editor: EditText? = null
        fun publish(action: String) {
            val input = editor ?: return
            if (!ready) return
            emit(JSONObject().put("token", token).put("action", action)
                .put("text", input.text.toString()).put("anchor", input.selectionStart.coerceAtLeast(0))
                .put("focus", input.selectionEnd.coerceAtLeast(0)).toString())
        }

        val input = object : EditText(activity) {
            override fun onSelectionChanged(start: Int, end: Int) {
                super.onSelectionChanged(start, end)
                publish("edit")
            }
        }.apply {
            gravity = Gravity.TOP or Gravity.START
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or
                InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
            imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setHorizontallyScrolling(false)
            hint = "Type…"
            contentDescription = "Terminal draft"
            setText(request.getString("text"))
            setSelection(request.getInt("anchor").coerceIn(0, length()),
                request.getInt("focus").coerceIn(0, length()))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
                override fun afterTextChanged(s: Editable?) { publish("edit") }
            })
        }
        editor = input
        ready = true

        val buttons = LinearLayout(activity).apply {
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            addView(Button(activity).apply {
                text = "Done"
                setOnClickListener { window.dismiss() }
            })
            addView(Button(activity).apply {
                text = "Send"
                setOnClickListener {
                    if (input.text.isNotEmpty()) {
                        submitted = true
                        publish("send")
                        window.dismiss()
                    }
                }
            })
        }
        val padding = (12 * activity.resources.displayMetrics.density).toInt()
        val panel = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(padding, padding, padding, padding)
            val background = android.util.TypedValue()
            activity.theme.resolveAttribute(android.R.attr.colorBackground, background, true)
            setBackgroundColor(background.data)
            addView(TextView(activity).apply {
                text = "Terminal draft"
                textSize = 17f
            })
            addView(input, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
            addView(buttons, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        }
        window.setContentView(panel)
        window.setOnDismissListener {
            if (!submitted) publish("close")
            ready = false
            if (dialog === window) dialog = null
        }
        window.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE or
                WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE)
        }
        window.show()
        window.window?.setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
        input.requestFocus()
        input.post {
            if (window.isShowing) {
                activity.getSystemService(InputMethodManager::class.java)
                    ?.showSoftInput(input, InputMethodManager.SHOW_IMPLICIT)
            }
        }
    }
}
