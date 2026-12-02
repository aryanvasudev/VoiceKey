package com.voicekey.app.ime

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.text.InputType
import android.util.Log
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.ImageButton
import android.widget.TextView
import androidx.core.content.ContextCompat
import com.voicekey.app.R
import com.voicekey.app.audio.VoiceKeyAudioRecorder
import com.voicekey.app.model.VoiceKeyModelManager
import com.voicekey.app.service.VoiceKeyAudioRecordingService
import com.voicekey.app.settings.SettingsActivity
import com.voicekey.app.settings.VoiceKeyPreferences
import com.voicekey.app.ui.WaveformView
import com.voicekey.core.VoiceKeyCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File

/**
 * VoiceKey Input Method Service.
 * Provides on-device voice dictation keyboard with real-time waveform visualization,
 * AudioRecord streaming, and direct InputConnection text insertion.
 */
class VoiceKeyInputMethodService : InputMethodService() {

    private val TAG = "VoiceKeyIME"

    private val serviceJob = SupervisorJob()
    private val serviceScope = CoroutineScope(Dispatchers.Main + serviceJob)
    private val mainHandler = Handler(Looper.getMainLooper())

    private val audioRecorder = VoiceKeyAudioRecorder()
    private lateinit var preferences: VoiceKeyPreferences
    private lateinit var modelManager: VoiceKeyModelManager
    private val engineMutex = Mutex()
    private var voiceKeyCore: VoiceKeyCore? = null
    private var loadedModelConfigKey: String? = null
    private var activeTranscriptionJob: Job? = null
    @Volatile
    private var isTranscribing = false

    // UI View references
    private var rootView: View? = null
    private var statusTextView: TextView? = null
    private var waveformView: WaveformView? = null
    private var micButton: ImageButton? = null
    private var switchKeyButtonTop: ImageButton? = null
    private var switchKeyButtonBottom: ImageButton? = null
    private var spaceButton: Button? = null
    private var backspaceButton: ImageButton? = null
    private var enterButton: ImageButton? = null

    override fun onCreate() {
        super.onCreate()
        preferences = VoiceKeyPreferences(this)
        modelManager = VoiceKeyModelManager(this)
        serviceScope.launch {
            ensureVoiceKeyEngineLoaded()
        }
    }

    override fun onCreateInputView(): View {
        val themedContext = android.view.ContextThemeWrapper(this, R.style.Theme_VoiceKey)
        val view = android.view.LayoutInflater.from(themedContext).inflate(R.layout.voicekey_keyboard_view, null)
        rootView = view

        statusTextView = view.findViewById(R.id.status_text)
        waveformView = view.findViewById(R.id.waveform_view)
        micButton = view.findViewById(R.id.btn_mic)
        switchKeyButtonTop = view.findViewById(R.id.btn_switch_keyboard_top)
        switchKeyButtonBottom = view.findViewById(R.id.btn_switch_keyboard)
        spaceButton = view.findViewById(R.id.btn_space)
        backspaceButton = view.findViewById(R.id.btn_backspace)
        enterButton = view.findViewById(R.id.btn_enter)

        setupListeners()
        return view
    }

    override fun onEvaluateInputViewShown(): Boolean {
        super.onEvaluateInputViewShown()
        return true
    }

    override fun onEvaluateFullscreenMode(): Boolean {
        return false
    }

    override fun onStartInputView(info: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        resetUiState()
        serviceScope.launch {
            val loaded = ensureVoiceKeyEngineLoaded()
            if (loaded != null && !audioRecorder.isRecording() && !isTranscribing) {
                resetUiState()
            }
        }
    }

    override fun onFinishInputView(finishingInput: Boolean) {
        activeTranscriptionJob?.cancel()
        activeTranscriptionJob = null
        isTranscribing = false
        if (audioRecorder.isRecording()) {
            stopAudioRecording(shouldTranscribe = false)
        }
        super.onFinishInputView(finishingInput)
    }

    override fun onDestroy() {
        activeTranscriptionJob?.cancel()
        activeTranscriptionJob = null
        isTranscribing = false
        if (audioRecorder.isRecording()) {
            stopAudioRecording(shouldTranscribe = false)
        }
        serviceJob.cancel()
        mainHandler.removeCallbacksAndMessages(null)
        voiceKeyCore?.close()
        voiceKeyCore = null
        loadedModelConfigKey = null
        super.onDestroy()
    }

    private fun setupListeners() {
        micButton?.setOnClickListener {
            vibrateFeedback()
            if (isTranscribing) {
                return@setOnClickListener
            }
            if (audioRecorder.isRecording()) {
                stopAudioRecording(shouldTranscribe = true)
            } else {
                startAudioRecording()
            }
        }

        val switchListener = View.OnClickListener {
            vibrateFeedback()
            switchKeyboard()
        }
        switchKeyButtonTop?.setOnClickListener(switchListener)
        switchKeyButtonBottom?.setOnClickListener(switchListener)

        spaceButton?.setOnClickListener {
            vibrateFeedback()
            currentInputConnection?.commitText(" ", 1)
        }

        backspaceButton?.setOnClickListener {
            vibrateFeedback()
            handleBackspace()
        }

        enterButton?.setOnClickListener {
            vibrateFeedback()
            handleEnter()
        }
    }

    private fun startAudioRecording() {
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO)
            != PackageManager.PERMISSION_GRANTED
        ) {
            statusTextView?.text = "Mic permission required (tap to grant)"
            statusTextView?.setOnClickListener {
                val intent = Intent(this, SettingsActivity::class.java).apply {
                    flags = Intent.FLAG_ACTIVITY_NEW_TASK
                }
                startActivity(intent)
            }
            Log.w(TAG, "RECORD_AUDIO permission not granted.")
            return
        }

        if (resolveCandidateModelFile() == null) {
            resetUiState()
            return
        }

        try {
            waveformView?.setRecording(true)
            micButton?.setColorFilter(Color.parseColor("#F1E9D8")) // Brand cream indicator while vermilion button pulses
            statusTextView?.text = getString(R.string.status_recording)

            audioRecorder.start { normalizedAmp ->
                mainHandler.post {
                    waveformView?.addAmplitude(normalizedAmp)
                }
            }
            VoiceKeyAudioRecordingService.start(this)
        } catch (e: Exception) {
            Log.e(TAG, "Failed to start audio recording", e)
            VoiceKeyAudioRecordingService.stop(this)
            statusTextView?.text = "Error starting recording"
            resetUiState()
        }
    }

    private fun stopAudioRecording(shouldTranscribe: Boolean) {
        waveformView?.setRecording(false)
        micButton?.clearColorFilter()
        VoiceKeyAudioRecordingService.stop(this)

        val pcmBytes = try {
            audioRecorder.stop()
        } catch (e: Exception) {
            Log.e(TAG, "Error stopping recorder", e)
            ByteArray(0)
        }

        if (!shouldTranscribe || pcmBytes.isEmpty()) {
            resetUiState()
            return
        }

        isTranscribing = true
        micButton?.isEnabled = false
        statusTextView?.text = getString(R.string.status_transcribing)

        activeTranscriptionJob?.cancel()
        activeTranscriptionJob = serviceScope.launch {
            try {
                val transcription = processAudioTranscription(pcmBytes)

                if (!transcription.isNullOrBlank()) {
                    currentInputConnection?.commitText(transcription, 1)
                    statusTextView?.text = getString(R.string.status_done)
                } else {
                    statusTextView?.text = "No speech detected"
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.e(TAG, "Transcription failed", e)
                statusTextView?.text = "Transcription failed"
            } finally {
                isTranscribing = false
                micButton?.isEnabled = true
                mainHandler.postDelayed({
                    if (!audioRecorder.isRecording() && !isTranscribing) {
                        resetUiState()
                    }
                }, 1500)
            }
        }
    }

    private suspend fun processAudioTranscription(pcmBytes: ByteArray): String? = withContext(Dispatchers.IO) {
        val prompt = preferences.customVocabulary.ifBlank { null }
        engineMutex.withLock {
            val core = ensureVoiceKeyEngineLoadedLocked()
            if (core == null) {
                Log.w(TAG, "No VoiceKeyCore engine or model file loaded.")
                return@withLock null
            }
            withContext(Dispatchers.Default) {
                try {
                    val samples = VoiceKeyCore.pcm16ToSamples(
                        pcmBytes = pcmBytes,
                        sampleRate = 16000,
                        channels = 1
                    )
                    if (!VoiceKeyCore.checkSpeech(samples)) {
                        Log.i(TAG, "VAD detected no speech in recorded audio.")
                        ""
                    } else {
                        val result = core.transcribe(
                            samples = samples,
                            initialPrompt = prompt
                        )
                        val trimmed = result.text.trim()
                        if (trimmed.isEmpty()) {
                            ""
                        } else {
                            VoiceKeyCore.transformText(trimmed, mode = 0).trim()
                        }
                    }
                } catch (e: Exception) {
                    Log.e(TAG, "Core transcribe failed: ${e.message}", e)
                    null
                }
            }
        }
    }

    private fun resolveCandidateModelFile(): File? {
        val activeModel = modelManager.getActiveModelFile()
        if (activeModel != null && activeModel.exists() && activeModel.canRead() && activeModel.length() >= 1_000_000L) {
            return activeModel
        }

        val possibleModelDirs = listOfNotNull(
            File(filesDir, "models"),
            getExternalFilesDir(null),
            filesDir
        )
        val modelNames = listOf(
            "ggml-tiny.en.bin",
            "ggml-tiny.bin",
            "ggml-base.en.bin",
            "ggml-base.bin",
            "ggml-small.en.bin",
            "ggml-small.bin",
            "model.bin"
        )
        for (dir in possibleModelDirs) {
            for (name in modelNames) {
                val candidate = File(dir, name)
                if (candidate.exists() && candidate.canRead() && candidate.length() >= 1_000_000L) {
                    return candidate
                }
            }
        }
        return null
    }

    private suspend fun ensureVoiceKeyEngineLoaded(): VoiceKeyCore? = withContext(Dispatchers.IO) {
        engineMutex.withLock {
            ensureVoiceKeyEngineLoadedLocked()
        }
    }

    private fun ensureVoiceKeyEngineLoadedLocked(): VoiceKeyCore? {
        val modelFile = resolveCandidateModelFile() ?: return null
        val threads = preferences.threadsCount
        val norm = preferences.autoNormalizeEnabled
        val punct = preferences.spokenPunctuationEnabled
        val language: String? = if (modelFile.name.endsWith(".en.bin")) "en" else null
        val desiredKey = "${modelFile.absolutePath}|$threads|$norm|$punct|$language"

        if (voiceKeyCore != null && loadedModelConfigKey == desiredKey) {
            return voiceKeyCore
        }

        return try {
            Log.i(TAG, "Initializing VoiceKeyCore with model at ${modelFile.absolutePath}")
            voiceKeyCore?.close()
            voiceKeyCore = null
            loadedModelConfigKey = null

            val created = VoiceKeyCore.create(
                modelPath = modelFile.absolutePath,
                threads = threads,
                language = language,
                enableNormalization = norm,
                enableSpokenPunctuation = punct
            )
            voiceKeyCore = created
            loadedModelConfigKey = desiredKey
            created
        } catch (e: Exception) {
            Log.e(TAG, "Failed initializing VoiceKeyCore with ${modelFile.absolutePath}", e)
            null
        }
    }

    private fun handleBackspace() {
        val ic = currentInputConnection ?: return
        val selectedText = ic.getSelectedText(0)
        if (selectedText.isNullOrEmpty()) {
            ic.deleteSurroundingTextInCodePoints(1, 0)
        } else {
            ic.commitText("", 1)
        }
    }

    private fun handleEnter() {
        val ic = currentInputConnection ?: return
        val info = currentInputEditorInfo
        val action = (info?.imeOptions ?: 0) and EditorInfo.IME_MASK_ACTION
        val isMultiLine = ((info?.inputType ?: 0) and InputType.TYPE_TEXT_FLAG_MULTI_LINE) != 0
        val noEnterAction = ((info?.imeOptions ?: 0) and EditorInfo.IME_FLAG_NO_ENTER_ACTION) != 0

        if (!isMultiLine &&
            !noEnterAction &&
            action != EditorInfo.IME_ACTION_NONE &&
            action != EditorInfo.IME_ACTION_UNSPECIFIED
        ) {
            ic.performEditorAction(action)
        } else {
            ic.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER))
            ic.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER))
        }
    }

    private fun switchKeyboard() {
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                switchToPreviousInputMethod()
            } catch (e: Exception) {
                imm.showInputMethodPicker()
            }
        } else {
            imm.showInputMethodPicker()
        }
    }

    private fun resetUiState() {
        if (voiceKeyCore == null && resolveCandidateModelFile() == null) {
            statusTextView?.text = "No model found. Tap to setup"
            statusTextView?.setOnClickListener {
                val intent = Intent(this, SettingsActivity::class.java).apply {
                    flags = Intent.FLAG_ACTIVITY_NEW_TASK
                }
                startActivity(intent)
            }
        } else {
            statusTextView?.text = getString(R.string.status_idle)
            statusTextView?.setOnClickListener(null)
        }
        waveformView?.setRecording(false)
        micButton?.clearColorFilter()
    }

    @SuppressLint("MissingPermission")
    private fun vibrateFeedback() {
        if (!preferences.hapticFeedbackEnabled) return

        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                val vibratorManager = getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager
                vibratorManager?.defaultVibrator?.vibrate(
                    VibrationEffect.createPredefined(VibrationEffect.EFFECT_CLICK)
                )
            } else {
                @Suppress("DEPRECATION")
                val vibrator = getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    vibrator?.vibrate(VibrationEffect.createOneShot(20, VibrationEffect.DEFAULT_AMPLITUDE))
                } else {
                    @Suppress("DEPRECATION")
                    vibrator?.vibrate(20)
                }
            }
        } catch (e: Exception) {
            Log.d(TAG, "Vibration feedback not available", e)
        }
    }
}
