<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
-->

<script setup lang="ts">
// Sigma Dialog Picker: the bar along the bottom of Sigma's window while
// another program is waiting for a Save, Open or Select Folder choice.

import {
  computed, nextTick, onMounted, onUnmounted, ref, watch,
} from 'vue';
import { useRouter } from 'vue-router';
import { storeToRefs } from 'pinia';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { useDialogPickerStore } from '@/modules/dialog-picker/stores/dialog-picker';

const router = useRouter();
const dialogPickerStore = useDialogPickerStore();
const {
  request,
  fileName,
  errorMessage,
  isResponding,
  requestCounter,
  currentFolder,
  selectedFiles,
  folderPath,
  canConfirm,
} = storeToRefs(dialogPickerStore);
const fileNameInput = ref<{ $el: HTMLInputElement } | null>(null);

const confirmLabel = computed(() => {
  switch (request.value?.kind) {
    case 'save':
      return 'Save';
    case 'open':
      return 'Open';
    case 'folder':
      return 'Select folder';
  }

  return 'OK';
});

const heading = computed(() => {
  if (!request.value) {
    return '';
  }

  const app = request.value.appName || 'A program';
  const title = request.value.dialogTitle || confirmLabel.value;
  return `${app}: ${title}`;
});

const openSummary = computed(() => {
  const count = selectedFiles.value.length;

  if (count === 0) {
    return 'Select a file, or double-click it.';
  }

  if (count === 1) {
    return selectedFiles.value[0].name;
  }

  return `${count} files selected`;
});

function selectNameWithoutExtension(input: HTMLInputElement) {
  input.focus();
  const dot = input.value.lastIndexOf('.');
  input.setSelectionRange(0, dot > 0 ? dot : input.value.length);
}

async function focusFileName() {
  await nextTick();
  const input = fileNameInput.value?.$el;

  if (input) {
    selectNameWithoutExtension(input);
  }
}

watch(requestCounter, () => {
  if (request.value?.kind === 'save') {
    void focusFileName();
  }
});

watch(() => dialogPickerStore.selectedFiles.map(entry => entry.path).join('|'), () => {
  dialogPickerStore.takeNameFromSelection();
});

function handleFileNameKeydown(event: KeyboardEvent) {
  // Keep Sigma's own keyboard shortcuts out of the file name box.
  event.stopPropagation();

  if (event.key === 'Enter') {
    event.preventDefault();
    void dialogPickerStore.confirm();
  }
  else if (event.key === 'Escape') {
    event.preventDefault();
    void dialogPickerStore.cancel();
  }
}

onMounted(() => {
  void dialogPickerStore.init({
    onRequestShown: async () => {
      if (router.currentRoute.value.name !== 'navigator') {
        await router.push({ name: 'navigator' });
      }
    },
  });
});

onUnmounted(() => {
  dialogPickerStore.dispose();
});
</script>

<!-- The texts below are English only on purpose: keeping them out of Sigma's
translation files keeps later Sigma releases easy to merge into this copy. -->
<!-- eslint-disable @intlify/vue-i18n/no-raw-text -->
<template>
  <div
    v-if="request"
    class="dialog-picker-bar"
  >
    <div class="dialog-picker-bar__info">
      <div
        class="dialog-picker-bar__heading"
        :title="request.ownerTitle"
      >
        {{ heading }}
      </div>
      <div
        v-if="request.kind === 'save'"
        class="dialog-picker-bar__detail"
        :title="currentFolder"
      >
        {{ currentFolder ? `Saving in ${currentFolder}` : 'Open a folder to save in' }}
      </div>
      <div
        v-else-if="request.kind === 'folder'"
        class="dialog-picker-bar__detail"
        :title="folderPath"
      >
        {{ folderPath || 'Open a folder' }}
      </div>
      <div
        v-else
        class="dialog-picker-bar__detail"
      >
        {{ openSummary }}
      </div>
    </div>

    <Input
      v-if="request.kind === 'save'"
      ref="fileNameInput"
      v-model="fileName"
      class="dialog-picker-bar__file-name"
      placeholder="File name"
      spellcheck="false"
      @keydown="handleFileNameKeydown"
    />

    <div class="dialog-picker-bar__buttons">
      <Button
        variant="ghost"
        size="sm"
        :disabled="isResponding"
        title="Close Sigma and show the program's own Windows window instead"
        @click="dialogPickerStore.useWindowsWindow()"
      >
        Use Windows window
      </Button>
      <Button
        variant="outline"
        size="sm"
        :disabled="isResponding"
        @click="dialogPickerStore.cancel()"
      >
        Cancel
      </Button>
      <Button
        size="sm"
        :disabled="!canConfirm"
        @click="dialogPickerStore.confirm()"
      >
        {{ confirmLabel }}
      </Button>
    </div>

    <div
      v-if="errorMessage"
      class="dialog-picker-bar__error"
    >
      {{ errorMessage }}
    </div>
  </div>
</template>

<style>
.dialog-picker-bar {
  display: flex;
  flex-shrink: 0;
  flex-wrap: wrap;
  align-items: center;
  padding: 10px 14px;
  border-top: 1px solid hsl(var(--border));
  background-color: hsl(var(--background-2));
  gap: 8px 14px;
}

.dialog-picker-bar__info {
  display: flex;
  min-width: 180px;
  flex: 1 1 220px;
  flex-direction: column;
  gap: 2px;
}

.dialog-picker-bar__heading {
  overflow: hidden;
  color: hsl(var(--foreground));
  font-size: 0.875rem;
  font-weight: 600;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dialog-picker-bar__detail {
  overflow: hidden;
  color: hsl(var(--muted-foreground));
  font-size: 0.8125rem;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dialog-picker-bar__file-name {
  min-width: 200px;
  flex: 2 1 320px;
}

.dialog-picker-bar__buttons {
  display: flex;
  flex-shrink: 0;
  align-items: center;
  gap: 8px;
}

.dialog-picker-bar__error {
  flex-basis: 100%;
  color: hsl(var(--destructive));
  font-size: 0.8125rem;
}
</style>
