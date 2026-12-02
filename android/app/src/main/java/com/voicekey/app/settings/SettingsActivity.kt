package com.voicekey.app.settings

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import android.provider.Settings
import android.text.Editable
import android.text.TextWatcher
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import androidx.lifecycle.lifecycleScope
import com.google.android.material.materialswitch.MaterialSwitch
import com.voicekey.app.R
import com.voicekey.app.model.ModelPreset
import com.voicekey.app.model.VoiceKeyModelManager
import kotlinx.coroutines.launch

/**
 * Settings & Model Manager Activity for VoiceKey Android.
 * Provides on-device model downloading with live progress and SHA-256 verification,
 * vocabulary prompting, haptic toggles, and system IME activation.
 */
class SettingsActivity : AppCompatActivity() {

    private lateinit var preferences: VoiceKeyPreferences
    private lateinit var modelManager: VoiceKeyModelManager

    private data class ModelCardViews(
        val presetId: String,
        val statusText: TextView,
        val actionButton: Button,
        val deleteButton: Button,
        val progressBar: ProgressBar
    )

    private lateinit var modelCards: List<ModelCardViews>

    private lateinit var editCustomVocabulary: EditText
    private lateinit var switchHaptic: MaterialSwitch
    private lateinit var switchSpokenPunctuation: MaterialSwitch
    private lateinit var switchAutoNormalize: MaterialSwitch

    private lateinit var btnEnableIme: Button
    private lateinit var btnSelectIme: Button

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_settings)

        preferences = VoiceKeyPreferences(this)
        modelManager = VoiceKeyModelManager(this)

        bindViews()
        loadPreferences()
        setupListeners()
        refreshModelStatuses()
        checkAndRequestPermissions()
    }

    private fun checkAndRequestPermissions() {
        val permissions = mutableListOf(android.Manifest.permission.RECORD_AUDIO)
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.TIRAMISU) {
            permissions.add(android.Manifest.permission.POST_NOTIFICATIONS)
        }
        val needed = permissions.filter {
            androidx.core.content.ContextCompat.checkSelfPermission(this, it) != android.content.pm.PackageManager.PERMISSION_GRANTED
        }
        if (needed.isNotEmpty()) {
            androidx.core.app.ActivityCompat.requestPermissions(this, needed.toTypedArray(), 101)
        }
    }

    private fun bindViews() {
        modelCards = listOf(
            ModelCardViews(
                presetId = "tiny.en",
                statusText = findViewById(R.id.txt_tiny_status),
                actionButton = findViewById(R.id.btn_action_tiny),
                deleteButton = findViewById(R.id.btn_delete_tiny),
                progressBar = findViewById(R.id.progress_tiny)
            ),
            ModelCardViews(
                presetId = "base.en",
                statusText = findViewById(R.id.txt_base_status),
                actionButton = findViewById(R.id.btn_action_base),
                deleteButton = findViewById(R.id.btn_delete_base),
                progressBar = findViewById(R.id.progress_base)
            ),
            ModelCardViews(
                presetId = "small.en",
                statusText = findViewById(R.id.txt_small_status),
                actionButton = findViewById(R.id.btn_action_small),
                deleteButton = findViewById(R.id.btn_delete_small),
                progressBar = findViewById(R.id.progress_small)
            )
        )

        editCustomVocabulary = findViewById(R.id.edit_custom_vocabulary)
        switchHaptic = findViewById(R.id.switch_haptic)
        switchSpokenPunctuation = findViewById(R.id.switch_spoken_punctuation)
        switchAutoNormalize = findViewById(R.id.switch_auto_normalize)

        btnEnableIme = findViewById(R.id.btn_enable_ime)
        btnSelectIme = findViewById(R.id.btn_select_ime)
    }

    private fun setupListeners() {
        btnEnableIme.setOnClickListener {
            startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
        }

        btnSelectIme.setOnClickListener {
            val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
            imm?.showInputMethodPicker()
        }

        for (card in modelCards) {
            val preset = VoiceKeyModelManager.PRESETS.first { it.id == card.presetId }
            card.actionButton.setOnClickListener {
                handleModelAction(preset, card)
            }
            card.deleteButton.setOnClickListener {
                modelManager.deleteModel(preset)
                refreshModelStatuses()
                Toast.makeText(this, "Deleted ${preset.name}", Toast.LENGTH_SHORT).show()
            }
        }

        editCustomVocabulary.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
                preferences.customVocabulary = s?.toString() ?: ""
            }
            override fun afterTextChanged(s: Editable?) {}
        })

        switchHaptic.setOnCheckedChangeListener { _, isChecked ->
            preferences.hapticFeedbackEnabled = isChecked
        }

        switchSpokenPunctuation.setOnCheckedChangeListener { _, isChecked ->
            preferences.spokenPunctuationEnabled = isChecked
        }

        switchAutoNormalize.setOnCheckedChangeListener { _, isChecked ->
            preferences.autoNormalizeEnabled = isChecked
        }
    }

    private fun loadPreferences() {
        editCustomVocabulary.setText(preferences.customVocabulary)
        switchHaptic.isChecked = preferences.hapticFeedbackEnabled
        switchSpokenPunctuation.isChecked = preferences.spokenPunctuationEnabled
        switchAutoNormalize.isChecked = preferences.autoNormalizeEnabled
    }

    private fun refreshModelStatuses() {
        for (card in modelCards) {
            val preset = VoiceKeyModelManager.PRESETS.first { it.id == card.presetId }
            updateCardUi(preset, card)
        }
    }

    private fun updateCardUi(
        preset: ModelPreset,
        card: ModelCardViews
    ) {
        val isDownloaded = modelManager.isModelDownloaded(preset)
        val isActive = preferences.selectedModelId == preset.id && isDownloaded

        card.progressBar.visibility = View.GONE
        card.actionButton.isEnabled = true
        card.deleteButton.visibility = if (isDownloaded) View.VISIBLE else View.GONE

        if (isActive) {
            card.statusText.text = "Active"
            card.statusText.setTextColor(Color.parseColor("#12332B")) // Deep Forest
            card.actionButton.text = "Selected"
            card.actionButton.isEnabled = false
        } else if (isDownloaded) {
            card.statusText.text = "Downloaded"
            card.statusText.setTextColor(Color.parseColor("#475B54"))
            card.actionButton.text = "Activate"
            card.actionButton.isEnabled = true
        } else {
            card.statusText.text = "Not Downloaded"
            card.statusText.setTextColor(Color.parseColor("#6B6558"))
            card.actionButton.text = "Download"
            card.actionButton.isEnabled = true
        }
    }

    private fun handleModelAction(
        preset: ModelPreset,
        card: ModelCardViews
    ) {
        val isDownloaded = modelManager.isModelDownloaded(preset)
        android.util.Log.i("VoiceKeySettings", "handleModelAction preset=${preset.id}, isDownloaded=$isDownloaded")
        if (isDownloaded) {
            // Activate model
            preferences.selectedModelId = preset.id
            preferences.selectedModelPath = modelManager.getModelFile(preset).absolutePath
            refreshModelStatuses()
            Toast.makeText(this, "${preset.name} selected as active model", Toast.LENGTH_SHORT).show()
        } else {
            // Trigger download
            card.actionButton.isEnabled = false
            card.progressBar.visibility = View.VISIBLE
            card.progressBar.progress = 0
            card.statusText.text = "Downloading..."
            card.statusText.setTextColor(Color.parseColor("#E4572E"))

            lifecycleScope.launch {
                android.util.Log.i("VoiceKeySettings", "Starting download for ${preset.id} from ${preset.url}")
                val result = modelManager.downloadModel(preset) { _, _, pct ->
                    runOnUiThread {
                        card.progressBar.progress = pct.toInt()
                        card.statusText.text = "Downloading (${pct.toInt()}%)"
                    }
                }

                if (result.isSuccess) {
                    android.util.Log.i("VoiceKeySettings", "Download succeeded: ${preset.id}")
                    preferences.selectedModelId = preset.id
                    preferences.selectedModelPath = result.getOrNull()?.absolutePath
                    Toast.makeText(this@SettingsActivity, "Download complete & verified!", Toast.LENGTH_SHORT).show()
                } else {
                    val err = result.exceptionOrNull()?.message ?: "Unknown error"
                    android.util.Log.e("VoiceKeySettings", "Download failed: $err", result.exceptionOrNull())
                    Toast.makeText(this@SettingsActivity, "Download failed: $err", Toast.LENGTH_LONG).show()
                }
                refreshModelStatuses()
            }
        }
    }
}
