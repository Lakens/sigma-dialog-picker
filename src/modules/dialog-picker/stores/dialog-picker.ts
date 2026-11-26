// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.

// Sigma Dialog Picker: the frontend half. The Rust module
// `src-tauri/src/dialog_picker.rs` hides another program's Save, Open or
// Select Folder window and sends a request here; the user chooses in Sigma
// and the choice is sent back with `dialog_picker_respond`.

import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { useNavigatorSelectionStore } from '@/stores/runtime/navigator-selection';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import { joinPath } from '@/utils/normalize-path';
import { isVirtualLocationPath } from '@/utils/virtual-path-constants';

export type DialogPickerKind = 'save' | 'open' | 'folder';

export type DialogPickerRequest = {
  id: number;
  kind: DialogPickerKind;
  dialogTitle: string;
  appName: string;
  ownerTitle: string;
  folder: string | null;
  fileName: string;
};

type DialogPickerAction = 'confirm' | 'cancel' | 'windows';

const REQUEST_EVENT = 'dialog-picker:request';
const CLOSED_EVENT = 'dialog-picker:closed';

function isAbsoluteWindowsPath(text: string): boolean {
  return /^[a-zA-Z]:[\\/]/.test(text) || /^[\\/]{2}[^\\/]/.test(text);
}

export const useDialogPickerStore = defineStore('dialog-picker', () => {
  const navigatorSelectionStore = useNavigatorSelectionStore();
  const workspacesStore = useWorkspacesStore();

  const request = ref<DialogPickerRequest | null>(null);
  const fileName = ref('');
  const errorMessage = ref('');
  const isResponding = ref(false);
  /** Increases with every new request, so the bar can focus its file name box. */
  const requestCounter = ref(0);
  let unlistenFunctions: UnlistenFn[] = [];
  let onRequestShown: ((request: DialogPickerRequest) => void | Promise<void>) | null = null;

  const isActive = computed(() => request.value !== null);

  const currentFolder = computed(() => {
    const path = navigatorSelectionStore.activePanePath || workspacesStore.currentTab?.path || '';
    return path && !isVirtualLocationPath(path) ? path : '';
  });

  const selectedEntries = computed(() => navigatorSelectionStore.selectedDirEntries);
  const selectedFiles = computed(() => selectedEntries.value.filter(entry => entry.is_file));
  const selectedFolders = computed(() => selectedEntries.value.filter(entry => entry.is_dir));

  /** The full path Save would use, or '' when it cannot save yet. */
  const savePath = computed(() => {
    const name = fileName.value.trim();

    if (!name) {
      return '';
    }

    if (isAbsoluteWindowsPath(name)) {
      return name;
    }

    if (!currentFolder.value || /[<>:"|?*]/.test(name)) {
      return '';
    }

    return joinPath(currentFolder.value, name);
  });

  /** The folder "Select folder" would choose. */
  const folderPath = computed(() => {
    if (selectedFolders.value.length === 1 && selectedFiles.value.length === 0) {
      return selectedFolders.value[0].path;
    }

    return currentFolder.value;
  });

  const canConfirm = computed(() => {
    if (!request.value || isResponding.value) {
      return false;
    }

    switch (request.value.kind) {
      case 'save':
        return savePath.value !== '';
      case 'open':
        return selectedFiles.value.length > 0;
      case 'folder':
        return folderPath.value !== '';
    }

    return false;
  });

  async function showRequest(newRequest: DialogPickerRequest) {
    request.value = newRequest;
    fileName.value = newRequest.fileName;
    errorMessage.value = '';
    isResponding.value = false;
    requestCounter.value += 1;

    if (newRequest.folder) {
      try {
        await workspacesStore.openPathInCurrentTab(newRequest.folder);
      }
      catch (error) {
        console.error('Dialog picker: failed to open the requested folder:', error);
      }
    }

    await onRequestShown?.(newRequest);
  }

  async function init(options: { onRequestShown: (request: DialogPickerRequest) => void | Promise<void> }) {
    onRequestShown = options.onRequestShown;

    if (unlistenFunctions.length === 0) {
      unlistenFunctions.push(await listen<DialogPickerRequest>(REQUEST_EVENT, (event) => {
        void showRequest(event.payload);
      }));
      unlistenFunctions.push(await listen<number>(CLOSED_EVENT, (event) => {
        if (request.value?.id === event.payload) {
          request.value = null;
        }
      }));
    }

    // A request can arrive before this window finished starting.
    const pending = await invoke<DialogPickerRequest | null>('dialog_picker_get_active');

    if (pending && pending.id !== request.value?.id) {
      await showRequest(pending);
    }
  }

  function dispose() {
    unlistenFunctions.forEach(unlisten => unlisten());
    unlistenFunctions = [];
    onRequestShown = null;
  }

  async function respond(action: DialogPickerAction, paths: string[] = []) {
    const current = request.value;

    if (!current || isResponding.value) {
      return;
    }

    isResponding.value = true;
    errorMessage.value = '';

    try {
      await invoke('dialog_picker_respond', {
        id: current.id,
        action,
        paths,
      });

      if (request.value?.id === current.id) {
        request.value = null;
      }
    }
    catch (error) {
      errorMessage.value = String(error);
    }
    finally {
      isResponding.value = false;
    }
  }

  function confirm() {
    if (!request.value || !canConfirm.value) {
      return;
    }

    switch (request.value.kind) {
      case 'save':
        return respond('confirm', [savePath.value]);
      case 'open':
        return respond('confirm', selectedFiles.value.map(entry => entry.path));
      case 'folder':
        return respond('confirm', [folderPath.value]);
    }
  }

  function cancel() {
    return respond('cancel');
  }

  function useWindowsWindow() {
    return respond('windows');
  }

  /**
   * Called when the user opens (double-clicks) a file in the navigator.
   * Returns true when the picker took the file, so it must not be opened.
   */
  function chooseOpenedFile(path: string): boolean {
    if (!request.value) {
      return false;
    }

    switch (request.value.kind) {
      case 'open':
        void respond('confirm', [path]);
        return true;
      case 'save':
        // As in the Windows Save window: choosing an existing file saves over
        // it (Windows asks first whether to replace it).
        void respond('confirm', [path]);
        return true;
      case 'folder':
        // Files cannot be chosen here; do nothing rather than open the file.
        return true;
    }

    return false;
  }

  /** Save mode: selecting one file in Sigma copies its name, as Windows does. */
  function takeNameFromSelection() {
    if (request.value?.kind === 'save' && selectedFiles.value.length === 1 && selectedFolders.value.length === 0) {
      fileName.value = selectedFiles.value[0].name;
    }
  }

  return {
    request,
    fileName,
    errorMessage,
    isResponding,
    requestCounter,
    isActive,
    currentFolder,
    selectedFiles,
    savePath,
    folderPath,
    canConfirm,
    init,
    dispose,
    confirm,
    cancel,
    useWindowsWindow,
    chooseOpenedFile,
    takeNameFromSelection,
  };
});
